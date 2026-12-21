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
use crate::strings::*;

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
    use crate::arith::*;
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
    assert_eq!(int_mod_at(7, 3, &loc), 1);
    assert_eq!(int_mod_at(-7, 3, &loc), 2);
    assert_eq!(int_mod_at(7, -3, &loc), -2);
    assert_eq!(int_mod_at(-7, -3, &loc), -1);
    assert_eq!(int_mod_at(i64::MIN, -1, &loc), 0);
    assert_eq!(int_pow_at(2, 10, &loc), 1024);
    assert_eq!(int_pow_at(-1, 1 << 40, &loc), 1);
    assert_eq!(int_pow_at(0, 0, &loc), 1);
    assert_eq!(int_pow_at(-2, 63, &loc), i64::MIN);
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
    assert_eq!(&*crate::dates::date_to_str(d), "2026-02-14");
    assert!(Date::of(2026, 2, 29).is_none());
    assert!(Date::of(2024, 2, 29).is_some());
    assert!(Date::of(1900, 2, 29).is_none());
    assert!(Date::of(2000, 2, 29).is_some());
    assert!(Date::of(2026, 13, 1).is_none());
    assert!(Date::of(2026, 4, 31).is_none());
    assert!(Date::of(0, 1, 1).is_none());
    assert!(d < Date::of(2026, 3, 1).unwrap());
    assert!(d < Date::of(2027, 1, 1).unwrap());
    assert_eq!(Date::of(2026, 2, 14).unwrap().weekday(), 5);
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
    assert_eq!(crate::core::list_max(ys.clone()), Some(5));
    assert_eq!(crate::core::list_min(ys.clone()), Some(1));
    assert_eq!(crate::core::list_max(List::<i64>::from_vec(vec![])), None);
    let words: List<Str> = ["b", "a", "c"].iter().map(|s| Str::from(*s)).collect();
    assert_eq!(crate::core::list_max(words.clone()).as_deref(), Some("c"));
    assert_eq!(crate::core::list_min(words).as_deref(), Some("a"));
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
    assert_eq!(crate::core::list_max(l(&[1.0, f64::NAN])), Some(1.0));
    assert!(crate::core::list_max(l(&[f64::NAN, 1.0])).unwrap().is_nan());
}

#[test]
fn str_len_counts_code_points() {
    assert_eq!(str_len(Str::from("")), 0);
    assert_eq!(str_len(Str::from("abc")), 3);
    assert_eq!(str_len(Str::from("héllo")), 5);
    assert_eq!(str_len(Str::from("日本")), 2);
    assert_eq!(str_len(Str::from("👍🏽")), 2);
}

#[test]
fn str_search_and_lower() {
    let s = Str::from("Hello World");
    let empty = Str::from("");
    assert!(
        str_contains(s.clone(), empty.clone())
            && str_startswith(s.clone(), empty.clone())
            && str_endswith(s.clone(), empty.clone())
    );
    assert!(str_contains(s.clone(), Str::from("lo W")));
    assert!(!str_contains(s.clone(), Str::from("hello")));
    assert!(
        str_startswith(s.clone(), Str::from("Hell"))
            && !str_startswith(s.clone(), Str::from("World"))
    );
    assert!(
        str_endswith(s.clone(), Str::from("World")) && !str_endswith(s.clone(), Str::from("Hell"))
    );
    assert_eq!(&*str_lower(Str::from("ÄB")), "äb");
}

#[test]
fn now_is_utc_and_recent() {
    let n = DateTime::now();
    assert_eq!(n.offset, 0);
    // 2026-01-01T00:00:00Z
    assert!(n.secs > 1_767_225_600);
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
    assert_eq!(&*str_slice(Str::from("héllo"), Some(1), Some(3)), "él");
}

#[test]
fn find_counts_code_points() {
    assert_eq!(str_find(Str::from("héllo"), Str::from("l")), Some(2));
    assert_eq!(str_find(Str::from("abc"), Str::from("")), Some(0));
    assert_eq!(str_find(Str::from("abc"), Str::from("z")), None);
}

#[test]
fn enumerate_and_zip_stop_at_the_shorter_list() {
    let xs = List::from_vec(vec!["a", "b", "c"]);
    assert_eq!(
        crate::core::enumerate(xs.clone()).as_slice(),
        &[(0, "a"), (1, "b"), (2, "c")]
    );
    let ys = List::from_vec(vec![10i64, 20]);
    assert_eq!(crate::core::zip(xs, ys).as_slice(), &[("a", 10), ("b", 20)]);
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

#[test]
fn an_iter_starts_again_at_each_for() {
    let it = crate::rust::Iter::of_list(List::from_vec(vec![1i64, 2]));
    let first: Vec<i64> = it.clone().into_iter().collect();
    let again: Vec<i64> = it.into_iter().collect();
    assert_eq!((first, again), (vec![1, 2], vec![1, 2]));
}

#[test]
fn datetime_parts_are_local_to_the_offset() {
    let t = DateTime::of(2026, 2, 14, 23, 30, 5, -60).unwrap();
    assert_eq!(
        (
            dates::datetime_hour(t),
            dates::datetime_minute(t),
            dates::datetime_second(t),
            dates::datetime_offset_minutes(t)
        ),
        (23, 30, 5, -60)
    );
    assert_eq!(dates::datetime_date(t), Date::of(2026, 2, 14).unwrap());
    let east = DateTime::of(2026, 2, 14, 0, 15, 0, 60).unwrap();
    assert_eq!(dates::datetime_date(east), Date::of(2026, 2, 14).unwrap());
    assert_eq!(dates::datetime_hour(east), 0);
}

#[test]
fn show_quotes_strings_inside_containers() {
    let strs = |xs: &[&str]| List::from_vec(xs.iter().map(|x| Str::from(*x)).collect::<Vec<_>>());
    assert_eq!(&*to_str(&strs(&["a", "b"])), "['a', 'b']");
    assert_eq!(
        &*to_str(&strs(&["it's", "q\"", "n\n", "\\"])),
        r#"["it's", 'q"', 'n\n', '\\']"#
    );
    assert_eq!(&*to_str(&Str::from("it's")), "it's");
    assert_eq!(
        &*to_str(&strs(&["a'\"", "\r\t\x01\x7f"])),
        r#"['a\'"', '\r\t\x01\x7f']"#
    );
    let opts = List::from_vec(vec![Some(Str::from("a")), None]);
    assert_eq!(&*to_str(&opts), "['a', None]");
    let dv = Dict::from_vec(vec![(Str::from("k"), Str::from("v"))]);
    assert_eq!(&*to_str(&dv), "{'k': 'v'}");
    let nested = List::from_vec(vec![List::from_vec(vec![1i64]), List::from_vec(vec![])]);
    assert_eq!(&*to_str(&nested), "[[1], []]");
    let d = Dict::from_vec(vec![(Str::from("a"), Some(1i64)), (Str::from("b"), None)]);
    assert_eq!(&*to_str(&d), "{'a': 1, 'b': None}");
    assert_eq!(&*to_str(&(Str::from("x"), 1i64)), "('x', 1)");
}
