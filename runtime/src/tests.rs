#[test]
fn float_keys_put_every_nan_last() {
    let neg_nan = -f64::NAN;
    assert!(neg_nan.is_nan() && neg_nan.is_sign_negative());
    let mut xs = [1.0, neg_nan, f64::NEG_INFINITY, f64::NAN, -0.0, 0.0];
    xs.sort_by(super::Key::key_cmp);
    assert_eq!(xs[..4], [f64::NEG_INFINITY, -0.0, 0.0, 1.0]);
    assert!(xs[0].is_sign_negative() && xs[1].is_sign_negative());
    assert!(xs[4].is_nan() && xs[5].is_nan());
}

#[test]
fn list_methods() {
    let xs = List::from_vec(vec![3i64, 1, 2]);
    let ok = |f: fn(i64) -> bool| move |x: i64| -> Result<bool, &'static str> { Ok(f(x)) };
    let doubled = list_map(&xs, &|x| Ok::<_, ()>(x * 2)).unwrap();
    assert_eq!(doubled.as_slice(), &[6, 2, 4]);
    let all_kept = list_filter(&xs, &ok(|_| true)).unwrap();
    assert_eq!(all_kept.as_slice(), &[3, 1, 2]);
    let big = list_filter(&xs, &ok(|x| x > 1)).unwrap();
    assert_eq!(big.as_slice(), &[3, 2]);
    let folded = list_fold(&xs, String::new(), &|acc, x| {
        Ok::<_, ()>(format!("{acc}{x}"))
    })
    .unwrap();
    assert_eq!(folded, "312");
    assert_eq!(list_find(&xs, &ok(|x| x < 3)), Ok(Some(1)));
    assert_eq!(list_find(&xs, &ok(|x| x > 9)), Ok(None));
    let empty: List<i64> = List::from_vec(vec![]);
    assert_eq!(list_any(&empty, &ok(|_| true)), Ok(false));
    assert_eq!(list_all(&empty, &ok(|_| false)), Ok(true));
    assert_eq!(list_sorted(&xs).as_slice(), &[1, 2, 3]);
}

#[test]
fn list_methods_stop_at_the_first_error_or_answer() {
    let xs = List::from_vec(vec![1i64, 2, 3, 4]);
    let seen = std::cell::RefCell::new(Vec::new());
    let r = list_any(&xs, &|x| {
        seen.borrow_mut().push(x);
        if x == 3 {
            Err("boom")
        } else {
            Ok(x == 2)
        }
    });
    assert_eq!(r, Ok(true));
    assert_eq!(*seen.borrow(), vec![1, 2]);
    seen.borrow_mut().clear();
    let r = list_find(&xs, &|x| {
        seen.borrow_mut().push(x);
        if x == 2 {
            Err("boom")
        } else {
            Ok(false)
        }
    });
    assert_eq!(r, Err("boom"));
    assert_eq!(*seen.borrow(), vec![1, 2]);
    let r = list_map(&xs, &|x| if x == 3 { Err(x) } else { Ok(x) });
    assert_eq!(r.err(), Some(3));
}

#[test]
fn sorting_is_stable_and_total() {
    let words = List::from_vec(
        vec!["bb", "a", "cc", "d"]
            .into_iter()
            .map(Str::from)
            .collect(),
    );
    let by_len = list_sorted_by(&words, &|w: Str| Ok::<_, ()>(w.len() as i64)).unwrap();
    let got: Vec<&str> = by_len.as_slice().iter().map(|s| &**s).collect();
    assert_eq!(got, vec!["a", "d", "bb", "cc"]);
    // Tuple keys compare item by item.
    let ns = List::from_vec(vec![(2i64, 1i64), (1, 5), (2, 0), (1, 2)]);
    let sorted = list_sorted_by(&ns, &|p: (i64, i64)| Ok::<_, ()>((p.0, -p.1))).unwrap();
    assert_eq!(sorted.as_slice(), &[(1, 5), (1, 2), (2, 1), (2, 0)]);
    // `-0.0` sorts before `0.0`, and `nan` after every number.
    let fs = List::from_vec(vec![f64::NAN, 1.0, 0.0, -0.0, f64::NEG_INFINITY]);
    let sorted = list_sorted(&fs);
    let s = sorted.as_slice();
    assert_eq!(s[0], f64::NEG_INFINITY);
    assert!(s[1] == 0.0 && s[1].is_sign_negative());
    assert!(s[2] == 0.0 && s[2].is_sign_positive());
    assert_eq!(s[3], 1.0);
    assert!(s[4].is_nan());
    // `key` runs once per element, in order, before sorting.
    let calls = std::cell::RefCell::new(Vec::new());
    let ns = List::from_vec(vec![3i64, 1, 2]);
    let _ = list_sorted_by(&ns, &|x| {
        calls.borrow_mut().push(x);
        Ok::<_, ()>(x)
    });
    assert_eq!(*calls.borrow(), vec![3, 1, 2]);
}
use super::*;

fn f(x: f64) -> String {
    let mut s = String::new();
    format_float(x, &mut s);
    s
}

#[test]
fn floats_like_python_repr() {
    assert_eq!(f(1.0), "1.0");
    assert_eq!(f(0.1), "0.1");
    assert_eq!(f(-2.5), "-2.5");
    assert_eq!(f(0.0), "0.0");
    assert_eq!(f(-0.0), "-0.0");
    assert_eq!(f(1e16), "1e+16");
    assert_eq!(f(1e15), "1000000000000000.0");
    assert_eq!(f(123456789.125), "123456789.125");
    assert_eq!(f(1.5e16), "1.5e+16");
    assert_eq!(f(0.0001), "0.0001");
    assert_eq!(f(0.00001), "1e-05");
    assert_eq!(f(1.5e-7), "1.5e-07");
    assert_eq!(f(1e100), "1e+100");
    assert_eq!(f(0.1 + 0.2), "0.30000000000000004");
    assert_eq!(f(9.223372036854776e18), "9.223372036854776e+18");
    assert_eq!(f(f64::INFINITY), "inf");
    assert_eq!(f(f64::NEG_INFINITY), "-inf");
    assert_eq!(f(f64::NAN), "nan");
    assert_eq!(f(5e-324), "5e-324");
    assert_eq!(f(1.7976931348623157e308), "1.7976931348623157e+308");
}

#[test]
fn floor_semantics() {
    assert_eq!(floor_div(7, 2), Some(3));
    assert_eq!(floor_div(-7, 2), Some(-4));
    assert_eq!(floor_div(7, -2), Some(-4));
    assert_eq!(floor_div(-7, -2), Some(3));
    assert_eq!(floor_div(-6, 2), Some(-3));
    assert_eq!(floor_div(1, 0), None);
    assert_eq!(floor_div(i64::MIN, -1), None);
    let loc = Loc {
        file: "t.ouro",
        line: 1,
        col: 1,
    };
    assert_eq!(modulo(7, 3, &loc), 1);
    assert_eq!(modulo(-7, 3, &loc), 2);
    assert_eq!(modulo(7, -3, &loc), -2);
    assert_eq!(modulo(-7, -3, &loc), -1);
    assert_eq!(modulo(i64::MIN, -1, &loc), 0);
    assert_eq!(pow(2, 10, &loc), 1024);
    assert_eq!(pow(-1, 1 << 40, &loc), 1);
    assert_eq!(pow(0, 0, &loc), 1);
    assert_eq!(pow(-2, 63, &loc), i64::MIN);
}

#[test]
fn show() {
    assert_eq!(&*to_str(&true), "True");
    assert_eq!(&*to_str(&Some(3i64)), "3");
    assert_eq!(&*to_str(&None::<i64>), "None");
    assert_eq!(&*to_str(&()), "None");
}

enum V {
    I(i64),
    F(f64),
    S(&'static str),
}

#[test]
fn dates() {
    let d = Date::of(2026, 2, 14).unwrap();
    assert_eq!((d.year(), d.month(), d.day()), (2026, 2, 14));
    assert!(Date::of(2026, 2, 29).is_none());
    assert!(Date::of(2024, 2, 29).is_some());
    assert!(Date::of(1900, 2, 29).is_none());
    assert!(Date::of(2000, 2, 29).is_some());
    assert!(Date::of(2026, 13, 1).is_none());
    assert!(Date::of(2026, 4, 31).is_none());
    assert!(Date::of(0, 1, 1).is_none());
    assert!(d < Date::of(2026, 3, 1).unwrap());
    assert!(d < Date::of(2027, 1, 1).unwrap());
    let mut out = String::new();
    Date::of(5, 1, 2).unwrap().show(&mut out);
    assert_eq!(out, "0005-01-02");
}

#[test]
fn datetimes() {
    let dt = |y, mo, d, h, mi, s, off| DateTime::of(y, mo, d, h, mi, s, off);
    assert!(dt(2026, 2, 29, 0, 0, 0, 0).is_none());
    assert!(dt(2026, 2, 14, 24, 0, 0, 0).is_none());
    assert!(dt(2026, 2, 14, -1, 0, 0, 0).is_none());
    assert!(dt(2026, 2, 14, 0, 60, 0, 0).is_none());
    assert!(dt(2026, 2, 14, 0, 0, 60, 0).is_none());
    assert!(dt(2026, 2, 14, 23, 59, 59, 0).is_some());
    assert!(dt(2026, 2, 14, 0, 0, 0, 1440).is_none());
    assert!(dt(2026, 2, 14, 0, 0, 0, -1440).is_none());
    assert!(dt(2026, 2, 14, 0, 0, 0, 1439).is_some());
    assert!(dt(2026, 2, 14, 0, 0, 0, -1439).is_some());
    let z = dt(2026, 2, 14, 9, 30, 0, 0).unwrap();
    let plus = dt(2026, 2, 14, 10, 30, 0, 60).unwrap();
    assert_eq!(z, plus);
    assert_ne!(z, dt(2026, 2, 14, 9, 30, 1, 0).unwrap());
    assert!(z < dt(2026, 2, 14, 9, 30, 1, 0).unwrap());
    assert!(dt(2026, 2, 14, 10, 0, 0, 120).unwrap() < z);
    assert_eq!(z.key_cmp(&plus), std::cmp::Ordering::Equal);
    let show = |v: DateTime| {
        let mut out = String::new();
        v.show(&mut out);
        out
    };
    assert_eq!(show(z), "2026-02-14T09:30:00Z");
    assert_eq!(show(plus), "2026-02-14T10:30:00+01:00");
    let minus = dt(2026, 2, 14, 9, 30, 0, -330).unwrap();
    assert_eq!(show(minus), "2026-02-14T09:30:00-05:30");
    // Before 1970.
    let old = dt(1969, 12, 31, 23, 59, 59, 0).unwrap();
    assert_eq!(old.secs, -1);
    assert_eq!(show(old), "1969-12-31T23:59:59Z");
    assert_eq!(
        show(dt(1, 1, 1, 0, 0, 0, 0).unwrap()),
        "0001-01-01T00:00:00Z"
    );
    // The offset moves the UTC moment across midnight; text keeps local time.
    let late = dt(2026, 12, 31, 23, 30, 0, -60).unwrap();
    assert_eq!(late, dt(2027, 1, 1, 0, 30, 0, 0).unwrap());
    assert_eq!(show(late), "2026-12-31T23:30:00-01:00");
}

#[test]
fn show_spec_matches_python() {
    let cases: &[(V, bool, bool, u64, bool, &str)] = &include!("show_spec_cases.in");
    for (v, left, zero, width, grouping, want) in cases {
        let spec = Spec {
            left: *left,
            zero: *zero,
            width: *width,
            grouping: *grouping,
            precision: 0,
        };
        let mut got = String::new();
        match v {
            V::I(n) => show_spec(n, &spec, &mut got),
            V::F(x) => show_spec(x, &spec, &mut got),
            V::S(s) => show_spec(&Str::from(*s), &spec, &mut got),
        }
        assert_eq!(
            &got, want,
            "left={left} zero={zero} width={width} grouping={grouping}"
        );
    }
}

#[test]
fn lists() {
    let xs: List<i64> = List::from_vec(vec![3, 1, 4]);
    assert_eq!(xs.len(), 3);
    assert_eq!(xs.get(0), Some(3));
    assert_eq!(xs.get(2), Some(4));
    assert_eq!(xs.get(3), None);
    assert_eq!(xs.get(-1), None);
    assert_eq!(xs.get(i64::MIN), None);
    let ys = List::concat(&xs, &List::from_vec(vec![1, 5]));
    assert_eq!(ys.as_slice(), &[3, 1, 4, 1, 5]);
    assert_eq!(
        ys.clone().into_iter().collect::<Vec<_>>(),
        vec![3, 1, 4, 1, 5]
    );
    assert_eq!(xs.map(Some).as_slice(), &[Some(3), Some(1), Some(4)]);
    assert!(xs == List::from_vec(vec![3, 1, 4]) && xs != ys);
    assert_eq!(max(&ys), Some(5));
    assert_eq!(min(&ys), Some(1));
    assert_eq!(max(&List::<i64>::from_vec(vec![])), None);
    let words: List<Str> = ["b", "a", "c"].iter().map(|s| Str::from(*s)).collect();
    assert_eq!(max(&words).as_deref(), Some("c"));
    assert_eq!(min(&words).as_deref(), Some("a"));
    assert_eq!(range(0, 4).as_slice(), &[0, 1, 2, 3]);
    assert_eq!(range(2, 2).len(), 0);
    assert_eq!(range(5, 2).len(), 0);
    assert_eq!(range(i64::MAX - 1, i64::MAX).as_slice(), &[i64::MAX - 1]);
    let loc = Loc {
        file: "t.ouro",
        line: 1,
        col: 1,
    };
    assert_eq!(sum_int(&ys, &loc), 14);
    assert_eq!(sum_int(&List::from_vec(vec![]), &loc), 0);
}

#[test]
fn float_sum_and_extremes_match_python() {
    let l = |v: &[f64]| List::from_vec(v.to_vec());
    assert_eq!(sum_float(&l(&[])), 0.0);
    assert_eq!(sum_float(&l(&[0.1; 10])), 1.0);
    assert_eq!(sum_float(&l(&[0.1, 0.2])), 0.30000000000000004);
    assert_eq!(sum_float(&l(&[1e100, 1.0, -1e100])), 1.0);
    assert_eq!(sum_float(&l(&[f64::INFINITY, 1.0])), f64::INFINITY);
    assert!(sum_float(&l(&[f64::INFINITY, f64::NEG_INFINITY])).is_nan());
    // Python: max([1.0, nan]) is 1.0, max([nan, 1.0]) is nan.
    assert_eq!(max(&l(&[1.0, f64::NAN])), Some(1.0));
    assert!(max(&l(&[f64::NAN, 1.0])).unwrap().is_nan());
}

#[test]
fn str_len_counts_code_points() {
    assert_eq!(str_len(&Str::from("")), 0);
    assert_eq!(str_len(&Str::from("abc")), 3);
    assert_eq!(str_len(&Str::from("héllo")), 5);
    assert_eq!(str_len(&Str::from("日本")), 2);
    assert_eq!(str_len(&Str::from("👍🏽")), 2);
}

#[test]
fn str_search_and_lower() {
    let s = Str::from("Hello World");
    let empty = Str::from("");
    assert!(str_contains(&s, &empty) && str_startswith(&s, &empty) && str_endswith(&s, &empty));
    assert!(str_contains(&s, &Str::from("lo W")));
    assert!(!str_contains(&s, &Str::from("hello")));
    assert!(str_startswith(&s, &Str::from("Hell")) && !str_startswith(&s, &Str::from("World")));
    assert!(str_endswith(&s, &Str::from("World")) && !str_endswith(&s, &Str::from("Hell")));
    assert_eq!(&*str_lower(&Str::from("ÄB")), "äb");
}

#[test]
fn now_is_utc_and_recent() {
    let n = DateTime::now();
    assert_eq!(n.offset, 0);
    // 2026-01-01T00:00:00Z
    assert!(n.secs > 1_767_225_600);
}

mod sorts {
    use crate::json::{parse, Problems};
    use crate::web::decode_sorts;

    const ALLOWED: [&str; 3] = ["title", "like_count", "author.handle"];

    type Sorts = Option<Vec<(usize, bool)>>;
    type Found = Vec<(String, String)>;

    fn run(text: &str, camel: bool) -> (Sorts, Found) {
        let mut p = Problems::new();
        let r = decode_sorts(&parse(text).unwrap(), &ALLOWED, camel, &mut p);
        (r, p.into_vec())
    }

    #[test]
    fn happy_path_and_default_direction() {
        let (r, p) = run(
            r#"[{"column": "title", "direction": "desc"}, {"column": "like_count"}]"#,
            false,
        );
        assert_eq!(r, Some(vec![(0, true), (1, false)]));
        assert!(p.is_empty());
        assert_eq!(run("[]", false).0, Some(vec![]));
    }

    #[test]
    fn camel_names_per_segment() {
        let (r, _) = run(
            r#"[{"column": "likeCount"}, {"column": "author.handle"}]"#,
            true,
        );
        assert_eq!(r, Some(vec![(1, false), (2, false)]));
        assert_eq!(run(r#"[{"column": "like_count"}]"#, true).0, None);
    }

    #[test]
    fn bad_column_lists_allowed() {
        let (r, p) = run(r#"[{"column": "nope"}]"#, true);
        assert_eq!(r, None);
        assert_eq!(p[0].0, "[0].column");
        assert!(p[0].1.contains("nope") && p[0].1.contains("likeCount, author.handle"));
    }

    #[test]
    fn bad_direction_and_shape() {
        let (r, p) = run(r#"[{"column": "title", "direction": "up"}]"#, false);
        assert_eq!(r, None);
        assert_eq!(p[0].0, "[0].direction");
        assert!(run(r#"{"column": "title"}"#, false).0.is_none());
        assert!(run(r#"["title"]"#, false).0.is_none());
        assert!(run(r#"[{"direction": "asc"}]"#, false).0.is_none());
    }
}

mod search {
    use crate::json::{parse, Problems};
    use crate::web::decode_search;

    fn run(text: &str) -> (Option<String>, Vec<(String, String)>) {
        let mut p = Problems::new();
        let r = decode_search(&parse(text).unwrap(), &mut p);
        (r, p.into_vec())
    }

    #[test]
    fn string_is_trimmed() {
        assert_eq!(run(r#"" Rust ""#), (Some("Rust".to_string()), vec![]));
    }

    #[test]
    fn null_and_blank_mean_no_search() {
        assert_eq!(run("null"), (None, vec![]));
        assert_eq!(run(r#""""#), (None, vec![]));
        assert_eq!(run(r#""  \t ""#), (None, vec![]));
    }

    #[test]
    fn other_types_are_problems() {
        for text in ["1", "true", "[]", r#"{"a": 1}"#] {
            let (r, p) = run(text);
            assert_eq!(r, None);
            assert_eq!(p.len(), 1, "{text}");
        }
    }
}

mod filters {
    use crate::json::{parse, Problems};
    use crate::web::{decode_filters, Filter, FilterCol, FilterKind, TextOp};

    const COLS: [FilterCol; 7] = [
        FilterCol {
            name: "title",
            kind: FilterKind::Text,
            nullable: false,
        },
        FilterCol {
            name: "like_count",
            kind: FilterKind::Range { int: true },
            nullable: false,
        },
        FilterCol {
            name: "posted_at",
            kind: FilterKind::DateTime,
            nullable: true,
        },
        FilterCol {
            name: "kind",
            kind: FilterKind::Enum(&["news", "memo"]),
            nullable: false,
        },
        FilterCol {
            name: "author_id",
            kind: FilterKind::Ids { int: true },
            nullable: false,
        },
        FilterCol {
            name: "pinned",
            kind: FilterKind::Boolean,
            nullable: false,
        },
        FilterCol {
            name: "score",
            kind: FilterKind::Range { int: false },
            nullable: false,
        },
    ];

    type Found = Vec<(String, String)>;

    fn run(text: &str, camel: bool) -> (Option<Vec<(usize, Filter)>>, Found) {
        let mut p = Problems::new();
        let r = decode_filters(&parse(text).unwrap(), &COLS, camel, &mut p);
        (r, p.into_vec())
    }

    #[test]
    fn filter_decode_success() {
        let (r, p) = run(
            r#"[
              {"type": "text", "column": "title", "operation": "contains", "value": "x"},
              {"type": "enum", "column": "title", "values": ["a"]},
              {"type": "range", "column": "likeCount", "start": 1, "finish": null},
              {"type": "date", "column": "postedAt", "start": "2026-12-01"},
              {"type": "null", "column": "postedAt", "isNull": true},
              {"type": "enum", "column": "kind", "values": ["news"]},
              {"type": "enum", "column": "authorId", "values": [1, "2"]},
              {"type": "boolean", "column": "pinned", "value": false},
              {"type": "range", "column": "score", "start": 0.5}
            ]"#,
            true,
        );
        assert!(p.is_empty(), "{p:?}");
        let r = r.unwrap();
        assert_eq!(r[0], (0, Filter::Text(TextOp::Contains, "x".into())));
        assert_eq!(r[1], (0, Filter::Strings(vec!["a".into()])));
        assert_eq!(r[2], (1, Filter::IntRange(Some(1), None)));
        assert_eq!(r[4], (2, Filter::IsNull(true)));
        assert_eq!(r[6], (4, Filter::Ints(vec![1, 2])));
        assert_eq!(r[7], (5, Filter::Boolean(false)));
        assert_eq!(r[8], (6, Filter::FloatRange(Some(0.5), None)));
        assert_eq!(run("[]", false).0, Some(vec![]));
    }

    #[test]
    fn filter_decode_snake_names_and_is_null() {
        let (r, _) = run(
            r#"[{"type": "null", "column": "posted_at", "is_null": false}]"#,
            false,
        );
        assert_eq!(r, Some(vec![(2, Filter::IsNull(false))]));
        assert!(run(
            r#"[{"type": "null", "column": "posted_at", "isNull": true}]"#,
            false
        )
        .0
        .is_none());
    }

    #[test]
    fn filter_decode_reports_every_problem() {
        let (r, p) = run(
            r#"[
              {"type": "text", "column": "nope", "operation": "contains", "value": "x"},
              {"type": "range", "column": "title", "start": 1},
              {"type": "text", "column": "title", "operation": "like", "value": "x"},
              {"type": "enum", "column": "kind", "values": ["news", "bogus"]},
              {"type": "enum", "column": "author_id", "values": ["abc", 1.5]},
              {"type": "date", "column": "posted_at", "start": "2026-12-05", "finish": "2026-12-01"},
              {"type": "date", "column": "posted_at", "start": "soon"},
              {"type": "range", "column": "like_count", "start": 1.5},
              {"type": "boolean", "column": "pinned", "value": true, "extra": 1},
              {"type": "null", "column": "title", "is_null": true}
            ]"#,
            false,
        );
        assert!(r.is_none());
        let at = |path: &str| {
            p.iter()
                .filter(|(k, _)| k == path)
                .map(|(_, m)| m.as_str())
                .collect::<Vec<_>>()
        };
        assert!(at("[0].column")[0].contains("title, like_count, posted_at, kind"));
        assert!(at("[1].type")[0].contains("text, enum"));
        assert!(at("[2].operation")[0].contains("equals, contains, starts_with, ends_with"));
        assert!(at("[3].values[1]")[0].contains("news, memo"));
        assert!(at("[4].values[0]")[0].contains("malformed id"));
        assert_eq!(at("[4].values[1]").len(), 1);
        assert!(at("[5].start")[0].contains("after finish"));
        assert_eq!(at("[6].start").len(), 1);
        assert!(at("[7].start")[0].contains("integer"));
        assert!(!at("[8].extra").is_empty());
        assert!(at("[9].type")[0].contains("text, enum"));
    }

    #[test]
    fn filter_decode_shape_errors() {
        for text in [
            "{}",
            "[1]",
            r#"[{"column": "title"}]"#,
            r#"[{"type": "text"}]"#,
            r#"[{"type": "zip", "column": "title"}]"#,
        ] {
            let (r, p) = run(text, false);
            assert!(r.is_none() && !p.is_empty(), "{text}");
        }
    }
}

#[test]
fn slices_clamp_to_the_value() {
    let xs = List::from_vec(vec![1i64, 2, 3, 4]);
    let s = |lo, hi| list_slice(&xs, lo, hi).as_slice().to_vec();
    assert_eq!(s(Some(1), Some(3)), [2, 3]);
    assert_eq!(s(None, Some(2)), [1, 2]);
    assert_eq!(s(Some(2), None), [3, 4]);
    assert_eq!(s(Some(-5), Some(99)), [1, 2, 3, 4]);
    assert_eq!(s(Some(3), Some(1)), Vec::<i64>::new());
    assert_eq!(&*str_slice(&Str::from("héllo"), Some(1), Some(3)), "él");
}

#[test]
fn find_counts_code_points() {
    assert_eq!(str_find(&Str::from("héllo"), &Str::from("l")), Some(2));
    assert_eq!(str_find(&Str::from("abc"), &Str::from("")), Some(0));
    assert_eq!(str_find(&Str::from("abc"), &Str::from("z")), None);
}

#[test]
fn enumerate_and_zip_stop_at_the_shorter_list() {
    let xs = List::from_vec(vec!["a", "b", "c"]);
    assert_eq!(
        crate::prelude::enumerate(xs.clone()).as_slice(),
        &[(0, "a"), (1, "b"), (2, "c")]
    );
    let ys = List::from_vec(vec![10i64, 20]);
    assert_eq!(
        crate::prelude::zip(xs, ys).as_slice(),
        &[("a", 10), ("b", 20)]
    );
}

#[derive(Clone, PartialEq, Debug)]
struct Unhashed(i64);
impl Nullable for Unhashed {}

#[test]
fn dicts_keep_insertion_order_and_find_keys_that_do_not_hash() {
    let d = Dict::from_vec(vec![
        (Unhashed(1), "a"),
        (Unhashed(2), "b"),
        (Unhashed(1), "c"),
    ]);
    assert_eq!(d.len(), 2);
    assert_eq!(d.get(&Unhashed(1)), Some("c"));
    let e = d.set(Unhashed(3), "d").without(&Unhashed(1));
    assert_eq!(e.keys().as_slice(), &[Unhashed(2), Unhashed(3)]);
    assert_eq!(d.len(), 2);
    let t = Dict::from_vec(vec![((1i64, Str::from("x")), true)]);
    assert!(t.contains(&(1, Str::from("x"))));
    assert!(d == Dict::from_vec(vec![(Unhashed(2), "b"), (Unhashed(1), "c")]));
}
