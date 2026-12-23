//! Modules written in Ouro and embedded in the compiler, so that
//! `from <name> import ...` can find them without a file on disk. They live in
//! the source map under the path `<ouro>/<name>.ouro`.
//!
//! `core.ouro` and `dates.ouro` aren't among them: they are the implicit
//! modules every file sees (`source::CORE_SRC`, `DATES_SRC`). The `ouro_testlib*` modules are
//! test-only: they are available when `cfg!(test)` is true or the environment
//! variable `OURO_TEST_LIBRARY` is set and non-empty.

use std::path::{Path, PathBuf};

/// Every embedded module as `(name, source)`.
const MODULES: &[(&str, &str)] = &[
    ("checks", include_str!("../../../../../library/checks.ouro")),
    ("deps", include_str!("../../../../../library/deps.ouro")),
    ("json", include_str!("../../../../../library/json.ouro")),
    ("macros", include_str!("../../../../../library/macros.ouro")),
    ("math", include_str!("../../../../../library/math.ouro")),
    ("orm", include_str!("../../../../../library/orm.ouro")),
    (
        "orm_syntax",
        include_str!("../../../../../library/orm_syntax.ouro"),
    ),
    (
        "ouro_testlib",
        include_str!("../../../../../library/ouro_testlib.ouro"),
    ),
    (
        "ouro_testlib_loc",
        include_str!("../../../../../library/ouro_testlib_loc.ouro"),
    ),
    ("regex", include_str!("../../../../../library/regex.ouro")),
    ("sql", include_str!("../../../../../library/sql.ouro")),
    ("sqlite", include_str!("../../../../../library/sqlite.ouro")),
    (
        "postgres",
        include_str!("../../../../../library/postgres.ouro"),
    ),
    ("web", include_str!("../../../../../library/web.ouro")),
    (
        "web_actions",
        include_str!("../../../../../library/web_actions.ouro"),
    ),
    (
        "web_listing",
        include_str!("../../../../../library/web_listing.ouro"),
    ),
    (
        "web_pages",
        include_str!("../../../../../library/web_pages.ouro"),
    ),
    (
        "web_routes",
        include_str!("../../../../../library/web_routes.ouro"),
    ),
    (
        "web_syntax",
        include_str!("../../../../../library/web_syntax.ouro"),
    ),
];

/// Whether the test-only modules can be imported.
fn test_modules_enabled() -> bool {
    cfg!(test) || std::env::var_os("OURO_TEST_LIBRARY").is_some_and(|v| !v.is_empty())
}

/// Whether `name` is a test-only module.
fn is_test_only(name: &str) -> bool {
    name.starts_with("ouro_testlib")
}

fn available(name: &str) -> bool {
    !is_test_only(name) || test_modules_enabled()
}

/// The source of the library module `name`, if there is one.
pub(crate) fn source(name: &str) -> Option<&'static str> {
    MODULES
        .iter()
        .find(|(n, _)| *n == name && available(n))
        .map(|(_, src)| *src)
}

/// The source-map path of the library module `name`.
pub(crate) fn path(name: &str) -> PathBuf {
    PathBuf::from(format!("<ouro>/{name}.ouro"))
}

/// The inverse of [`path`]: the name of the library module at `path`, if it is
/// one of the available library modules.
pub(crate) fn name_of(path: &Path) -> Option<&'static str> {
    let file = path.strip_prefix("<ouro>").ok()?.to_str()?;
    let name = file.strip_suffix(".ouro")?;
    MODULES
        .iter()
        .find(|(n, _)| *n == name && available(n))
        .map(|(n, _)| *n)
}

/// The names of the available library modules.
// used by the tests and the language server in a later step
#[allow(dead_code)]
pub(crate) fn names() -> Vec<&'static str> {
    MODULES
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| available(n))
        .collect()
}

/// The shipped modules that define macros, `macros` first.
pub(crate) fn macro_modules() -> Vec<&'static str> {
    let mut names: Vec<&str> = MODULES
        .iter()
        .filter(|(n, src)| !is_test_only(n) && src.lines().any(|l| l.starts_with("macro ")))
        .map(|(n, _)| *n)
        .filter(|n| *n != "macros")
        .collect();
    names.insert(0, "macros");
    names
}
