use super::*;

const LIB: &str = "\
record Item:
    name: str
    private secret: int

def make(n: str) -> Item:
    return Item(name=n, secret=1)

def size(i: Item) -> int:
    return i.secret
";
const MAIN: &str = "\
from lib import Item, size
import lib

def main() -> None:
    a = lib.make(\"x\")
    print(size(a))
    b: Item = a
    print(b.name)
";

fn project(tag: &str, main: &str, lib: &str) -> (PathBuf, HashMap<String, String>) {
    let dir = std::env::temp_dir().join(format!("ouro-lsp-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    std::fs::write(dir.join("lib.ouro"), "").unwrap();
    let mut docs = HashMap::new();
    docs.insert(path_to_uri(&dir.join("main.ouro")), main.to_string());
    docs.insert(path_to_uri(&dir.join("lib.ouro")), lib.to_string());
    (dir, docs)
}

fn pos(text: &str, needle: &str, n: usize) -> Value {
    let at = text.match_indices(needle).nth(n).unwrap().0;
    LineIndex::new(text).position(at)
}

#[test]
fn unsaved_buffers_are_checked_as_a_project() {
    let (dir, docs) = project("diag", MAIN, LIB);
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let lib_uri = path_to_uri(&dir.join("lib.ouro"));
    let c = check(&docs, &main_uri).unwrap();
    let d = c.diagnostics();
    assert_eq!(d[&main_uri], Vec::<Value>::new(), "{:?}", d[&main_uri]);
    assert_eq!(d[&lib_uri], Vec::<Value>::new());

    // An edit to lib.ouro that removes `size` breaks main.ouro only.
    let mut docs = docs;
    docs.insert(lib_uri.clone(), LIB.replace("def size", "def sizes"));
    let d = check(&docs, &main_uri).unwrap().diagnostics();
    assert_eq!(d[&main_uri].len(), 1, "{:?}", d[&main_uri]);
    assert!(d[&main_uri][0]["message"]
        .as_str()
        .unwrap()
        .contains("size"));
    assert_eq!(d[&lib_uri], Vec::<Value>::new());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn definitions_and_hover_cross_files() {
    let (dir, docs) = project("nav", MAIN, LIB);
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let lib_uri = path_to_uri(&dir.join("lib.ouro"));
    let c = check(&docs, &main_uri).unwrap();
    let lib_line = |needle: &str| pos(LIB, needle, 0)["line"].clone();
    let def = |needle: &str, n: usize| c.definition(&main_uri, &pos(MAIN, needle, n));
    // A call of an imported function, a type annotation, `m.f`.
    for (needle, n, decl) in [
        ("size(a)", 0, "def size"),
        ("Item = a", 0, "record Item"),
        ("make", 0, "def make"),
    ] {
        let d = def(needle, n);
        assert_eq!(d["uri"], json!(lib_uri), "{needle}: {d}");
        assert_eq!(d["range"]["start"]["line"], lib_line(decl), "{needle}: {d}");
    }
    // The names on the import line itself, and the module path.
    for (needle, decl) in [("size", "def size"), ("Item", "record Item")] {
        let d = def(needle, 0);
        assert_eq!(d["uri"], json!(lib_uri), "import {needle}: {d}");
        assert_eq!(
            d["range"]["start"]["line"],
            lib_line(decl),
            "import {needle}: {d}"
        );
    }
    let d = def("lib", 0);
    assert_eq!(d["uri"], json!(lib_uri), "{d}");
    let h = c.hover(&main_uri, &pos(MAIN, "lib", 0));
    assert!(
        h["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("module lib"),
        "{h}"
    );
    let h = c.hover(&main_uri, &pos(MAIN, "size(a)", 0));
    assert!(
        h["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("def size(i: Item) -> int"),
        "{h}"
    );
    let h = c.hover(&main_uri, &pos(MAIN, "make", 0));
    assert!(
        h["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("def make"),
        "{h}"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn ledger_example_has_no_diagnostics_and_navigates_across_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/ledger");
    let root = root.canonicalize().unwrap();
    let main = root.join("main.ouro");
    let main_uri = path_to_uri(&main);
    let c = check(&HashMap::new(), &main_uri).unwrap();
    let d = c.diagnostics();
    assert!(d.values().all(Vec::is_empty), "{d:?}");
    let text = std::fs::read_to_string(&main).unwrap();
    // `InvoiceRecognition.descriptor` is the posting declared in invoices.ouro.
    let def = c.definition(&main_uri, &pos(&text, "descriptor", 0));
    assert!(
        def["uri"].as_str().unwrap().ends_with("invoices.ouro"),
        "{def}"
    );
    // A hook's name in the posting jumps to the contract in ledger.ouro.
    let inv = root.join("invoices.ouro");
    let inv_uri = path_to_uri(&inv);
    let itext = std::fs::read_to_string(&inv).unwrap();
    let first_hook = itext[itext.find("posting InvoiceRecognition").unwrap()..]
        .find("def ")
        .map(|i| i + itext.find("posting InvoiceRecognition").unwrap() + 4)
        .unwrap();
    let p = LineIndex::new(&itext).position(first_hook);
    let def = c.definition(&inv_uri, &p);
    assert!(
        def["uri"].as_str().unwrap().ends_with("ledger.ouro"),
        "{def}"
    );
}

#[test]
fn a_file_outside_any_project_is_not_a_project() {
    assert!(check(&HashMap::new(), "untitled:Untitled-1").is_none());
}

#[test]
fn imports_of_a_library_module_jump_to_the_extracted_file() {
    let main =
        "from ouro_testlib import greet\n\ndef main() -> None:\n    print(greet(\"x\").text)\n";
    let dir = std::env::temp_dir().join(format!("ouro-lsp-libmod-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let docs = HashMap::from([(main_uri.clone(), main.to_string())]);
    let c = check(&docs, &main_uri).unwrap();
    let lib = library::source("ouro_testlib").unwrap();
    let extracted = extract("ouro_testlib").unwrap();
    assert_eq!(std::fs::read_to_string(&extracted).unwrap(), lib);
    let want_line = pos(lib, "def greet", 0)["line"].clone();
    for n in [0, 1] {
        let d = c.definition(&main_uri, &pos(main, "greet", n));
        assert_eq!(d["uri"], json!(path_to_uri(&extracted)), "{d}");
        assert_eq!(d["range"]["start"]["line"], want_line, "{d}");
    }
    let h = c.hover(&main_uri, &pos(main, "greet(", 0));
    let text = h["contents"]["value"].as_str().unwrap();
    assert!(text.contains("def greet(name: str) -> Greeting"), "{h}");
    assert!(c.diagnostics().values().all(Vec::is_empty));
    assert!(!c.diagnostics().contains_key(&path_to_uri(&extracted)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn checks_module_hover_definition_and_no_library_diagnostics() {
    let main = "from checks import Invalid, between, length\n\n\ndef main() -> None:\n    try:\n        length(\"abc\", 1, 5)\n        between(3, 1, 5)\n    except Invalid as e:\n        print(e.message)\n";
    let dir = std::env::temp_dir().join(format!("ouro-lsp-checks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let docs = HashMap::from([(main_uri.clone(), main.to_string())]);
    let c = check(&docs, &main_uri).unwrap();
    let hover = |needle: &str, n: usize| -> String {
        let h = c.hover(&main_uri, &pos(main, needle, n));
        h["contents"]["value"].as_str().unwrap_or("").to_string()
    };
    let between = hover("between(3", 0);
    assert!(
        between.contains("def between(x: int, low: int, high: int) -> None raises Invalid"),
        "{between}"
    );
    let invalid = hover("Invalid as", 0);
    assert!(invalid.contains("Invalid"), "{invalid}");
    let message = hover("message)", 0);
    assert!(message.contains("message: str"), "{message}");
    let lib = library::source("checks").unwrap();
    let extracted = extract("checks").unwrap();
    let d = c.definition(&main_uri, &pos(main, "length(\"", 0));
    assert_eq!(d["uri"], json!(path_to_uri(&extracted)), "{d}");
    assert_eq!(
        d["range"]["start"]["line"],
        pos(lib, "def length", 0)["line"]
    );
    // In the library file itself the bound shows, and `full_match` resolves.
    let ext_uri = path_to_uri(&extracted);
    let h = c.hover(&ext_uri, &pos(lib, "between", 0));
    let decl = h["contents"]["value"].as_str().unwrap_or("");
    assert!(
        decl.contains("def between[T: Ord](x: T, low: T, high: T) -> None raises Invalid"),
        "{h}"
    );
    let h = c.hover(&ext_uri, &pos(lib, "full_match(s", 0));
    let fm = h["contents"]["value"].as_str().unwrap_or("");
    assert!(
        fm.contains("full_match(s: str, pattern: str) -> bool"),
        "{h}"
    );
    assert!(c.diagnostics().values().all(Vec::is_empty));
    assert!(!c.diagnostics().contains_key(&path_to_uri(&extracted)));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn checked_hover_and_constructor_raises() {
    let main = "from checks import Checked, Invalid\n\n\nrecord Handle(str) implements Checked:\n    def check(self) -> None raises Invalid:\n        if self.value == \"\":\n            raise Invalid(message=\"empty\")\n\n\ndef main() -> None:\n    name = \"x\"\n    const = Handle(\"y\")\n    try:\n        print(Handle(name).value)\n    except Invalid as e:\n        print(e.message)\n    print(const.value)\n";
    let dir = std::env::temp_dir().join(format!("ouro-lsp-checked-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let docs = HashMap::from([(main_uri.clone(), main.to_string())]);
    let c = check(&docs, &main_uri).unwrap();
    let hover = |needle: &str, n: usize| -> String {
        let h = c.hover(&main_uri, &pos(main, needle, n));
        h["contents"]["value"].as_str().unwrap_or("").to_string()
    };
    for (needle, n) in [("Checked", 0), ("Checked:", 0)] {
        let text = hover(needle, n);
        assert!(text.contains("contract Checked (from checks)"), "{text}");
        assert!(
            text.contains("def check(self) -> None raises Invalid"),
            "{text}"
        );
        assert!(text.contains("raise `Invalid`"), "{text}");
        let _ = c.definition(&main_uri, &pos(main, needle, n));
    }
    let call = hover("Handle(name", 0);
    assert!(call.contains("can raise Invalid"), "{call}");
    let literal = hover("Handle(\"y", 0);
    assert!(!literal.contains("can raise"), "{literal}");
    assert!(
        c.diagnostics().values().all(Vec::is_empty),
        "{:?}",
        c.diagnostics()
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn json_hover_and_generated_calls() {
    let main = "from json import Json, ValidationError\n\n\nrecord User implements Json:\n    name: str\n\n\ndef main() -> None:\n    u = User(name=\"a\")\n    text = u.encode()\n    try:\n        back = User.decode(text)\n        print(back.name)\n    except ValidationError as e:\n        print(e.status)\n";
    let dir = std::env::temp_dir().join(format!("ouro-lsp-json-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let docs = HashMap::from([(main_uri.clone(), main.to_string())]);
    let c = check(&docs, &main_uri).unwrap();
    let hover = |needle: &str, n: usize| -> String {
        let h = c.hover(&main_uri, &pos(main, needle, n));
        h["contents"]["value"].as_str().unwrap_or("").to_string()
    };
    for (needle, n) in [("Json", 0), ("Json:", 0)] {
        let text = hover(needle, n);
        assert!(text.contains("contract Json (from json)"), "{text}");
        assert!(
            text.contains("def encode(self, names: Names = Names.AsWritten) -> str"),
            "{text}"
        );
        assert!(
            text.contains(
                "def decode(text: str, names: Names = Names.AsWritten) -> Self raises ValidationError"
            ),
            "{text}"
        );
        let _ = c.definition(&main_uri, &pos(main, needle, n));
    }
    let enc = hover("encode()", 0);
    assert!(
        enc.contains("def encode(self, names: Names = Names.AsWritten) -> str"),
        "{enc}"
    );
    assert!(enc.contains("`User`"), "{enc}");
    let dec = hover("decode(text", 0);
    assert!(
        dec.contains(
            "def decode(text: str, names: Names = Names.AsWritten) -> User raises ValidationError"
        ),
        "{dec}"
    );
    let def = c.definition(&main_uri, &pos(main, "decode(text", 0));
    assert!(!def.is_null(), "{def}");
    assert!(
        c.diagnostics().values().all(Vec::is_empty),
        "{:?}",
        c.diagnostics()
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn json_names_hover_and_definition() {
    let main = "from json import Json, Names\n\n\nrecord User implements Json:\n    name: str\n\n\ndef main() -> None:\n    u = User(name=\"a\")\n    text = u.encode(names=Names.Camel)\n    print(text)\n";
    let dir = std::env::temp_dir().join(format!("ouro-lsp-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.ouro"), "").unwrap();
    let main_uri = path_to_uri(&dir.join("main.ouro"));
    let docs = HashMap::from([(main_uri.clone(), main.to_string())]);
    let c = check(&docs, &main_uri).unwrap();
    let hover = |needle: &str, n: usize| -> String {
        let h = c.hover(&main_uri, &pos(main, needle, n));
        h["contents"]["value"].as_str().unwrap_or("").to_string()
    };
    let enc = hover("encode(names", 0);
    assert!(
        enc.contains("def encode(self, names: Names = Names.AsWritten) -> str"),
        "{enc}"
    );
    let kw = hover("names=Names", 0);
    assert!(kw.contains("names: Names"), "{kw}");
    let d = c.definition(&main_uri, &pos(main, "names=Names", 0));
    assert!(
        d["uri"].as_str().is_some_and(|u| u.ends_with("json.ouro")),
        "{d}"
    );
    let ty = hover("Names.Camel", 0);
    assert!(ty.contains("Names"), "{ty}");
    let case = hover("Camel", 0);
    assert!(case.contains("Camel"), "{case}");
    for (needle, n) in [("Names.Camel", 0), ("Names", 0)] {
        let d = c.definition(&main_uri, &pos(main, needle, n));
        assert!(
            d["uri"].as_str().is_some_and(|u| u.ends_with("json.ouro")),
            "{needle}: {d}"
        );
    }
    assert!(
        c.diagnostics().values().all(Vec::is_empty),
        "{:?}",
        c.diagnostics()
    );
    std::fs::remove_dir_all(dir).ok();
}
