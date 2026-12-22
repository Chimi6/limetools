//! Steps against plain twins on random tables big enough to cross chunks.

mod common;
use common::*;
use std::rc::Rc;
use table::csv::formula_like;
use table::date::{Months, Order};
use table::distinct::{Characters, DistinctWork};
use table::filter::{Filter, Program};
use table::guess::{GuessWork, Hints};
use table::ops::{
    Change, Cut, Dedupe, Edit, FLAG_CUT, FLAG_MISSING, FLAG_PROBLEM, FillDown, Find, Merge, Split,
    drop_rows, rows_hash, set_cells, window,
};
use table::sort::{Key, Sort};
use table::stats::Stats;
use table::{Error, Job, Kind, Output, ReadSpec, Table};

type Row = Vec<Option<Vec<u8>>>;

const WORDS: &[&str] = &[
    "Oslo",
    "oslo",
    " Oslo",
    "PARIS",
    "Paris ",
    "Zürich",
    "zürich",
    "",
    "\0",
    "\0",
    "a  b",
    "a\u{a0}b",
    "İstanbul",
    "x-y-z",
    "ΟΔΟΣ",
    "οδος",
];

/// id (all different), word (few), number text, word again (few).
fn random(rng: &mut Rng, n: usize) -> Rows {
    (0..n)
        .map(|i| {
            let word = |r: &mut Rng| {
                let w = *r.pick(WORDS);
                if w == "\0" { None } else { cell(w) }
            };
            let number = match rng.below(12) {
                0 => None,
                1 => cell("n/a"),
                2 => cell("-"),
                _ => cell(&format!(
                    "{:.2}",
                    (rng.below(200_000) as f64 - 100_000.0) / 100.0
                )),
            };
            vec![
                cell(&format!("id{}", i * 31 % n)),
                word(rng),
                number,
                word(rng),
            ]
        })
        .collect()
}

fn money(t: &Table) -> Table {
    let s = ReadSpec {
        blanks: vec![b"-".to_vec()],
        ..ReadSpec::number(b'.', 0)
    };
    typed(t, 2, s)
}

/// A random order and selection.
fn shuffled(rng: &mut Rng, t: &Table) -> Table {
    let mut v: Vec<u32> = (0..t.base as u32).filter(|_| rng.below(4) > 0).collect();
    for i in (1..v.len()).rev() {
        v.swap(i, rng.below(i + 1));
    }
    t.with_view(v)
}

fn hundredths(t: Option<&Vec<u8>>) -> Option<i64> {
    let s = std::str::from_utf8(t?).ok()?;
    s.contains('.').then(|| s.replace('.', "").parse().unwrap())
}

fn sizes() -> [usize; 4] {
    [0, 1, 1000, 140_000]
}

#[test]
fn numbers_sort_stably_with_blanks_last() {
    let mut rng = Rng(3);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &money(&table(&rows)));
        for desc in [false, true] {
            let keys = vec![Key {
                col: 2,
                desc,
                weights: None,
            }];
            let (got, _) = run(Job::new(Sort::new(&t, keys).unwrap()));
            let mut want: Vec<u32> = (0..t.rows()).map(|i| t.id(i) as u32).collect();
            want.sort_by_key(|&i| {
                let c = rows[i as usize][2].as_ref();
                match hundredths(c) {
                    Some(v) => (0, if desc { -v } else { v }),
                    None if c.is_some_and(|c| c == b"n/a") => (1, 0),
                    None => (2, 0),
                }
            });
            assert_eq!(**got.view.as_ref().unwrap(), want, "{n} {desc}");
        }
    }
}

#[test]
fn text_sorts_and_later_keys_break_ties() {
    let mut rng = Rng(4);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &money(&table(&rows)));
        let keys = vec![
            Key {
                col: 1,
                desc: true,
                weights: None,
            },
            Key {
                col: 0,
                desc: false,
                weights: None,
            },
        ];
        let (got, _) = run(Job::new(Sort::new(&t, keys).unwrap()));
        let mut want: Vec<u32> = (0..t.rows()).map(|i| t.id(i) as u32).collect();
        let blank = |c: &Option<Vec<u8>>| c.as_ref().is_none_or(Vec::is_empty);
        want.sort_by(|&a, &b| {
            let (a, b) = (&rows[a as usize], &rows[b as usize]);
            blank(&a[1])
                .cmp(&blank(&b[1]))
                .then_with(|| {
                    if blank(&a[1]) {
                        std::cmp::Ordering::Equal
                    } else {
                        b[1].cmp(&a[1])
                    }
                })
                .then_with(|| a[0].cmp(&b[0]))
        });
        assert_eq!(**got.view.as_ref().unwrap(), want, "{n}");
    }
}

fn low(s: &[u8]) -> String {
    String::from_utf8_lossy(s).to_lowercase().replace('ς', "σ")
}

fn text_op(col: u32, test: u8, case: u8, what: &str) -> Vec<u8> {
    let mut p = vec![4];
    p.extend(col.to_le_bytes());
    p.extend([test, case]);
    p.extend((what.len() as u32).to_le_bytes());
    p.extend(what.as_bytes());
    p
}

#[test]
fn filters_match_a_plain_twin() {
    let mut rng = Rng(5);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &money(&table(&rows)));
        let keep = |code: &[u8], f: &dyn Fn(&Row) -> bool| {
            let (got, gone) = run(Job::new(Filter::new(&t, code).unwrap()));
            let want: Vec<u32> = (0..t.rows())
                .map(|i| t.id(i) as u32)
                .filter(|&i| f(&rows[i as usize]))
                .collect();
            assert_eq!(gone as usize, t.rows() - want.len());
            assert_eq!(**got.view.as_ref().unwrap(), want);
        };
        let has = |c: &Option<Vec<u8>>, w: &str| c.as_ref().is_some_and(|c| low(c).contains(w));
        keep(&text_op(1, 0, 0, "OSL"), &|r| has(&r[1], "osl"));
        keep(&text_op(3, 0, 0, "ΔΟΣ"), &|r| has(&r[3], "δοσ"));
        keep(&text_op(1, 3, 1, "Oslo"), &|r| r[1] == cell("Oslo"));
        let mut not = text_op(1, 0, 0, "osl");
        not.push(3);
        keep(&not, &|r| !has(&r[1], "osl"));
        // In a list, or blank.
        let mut within = vec![5, 1, 0, 0, 0, 1];
        within.extend(1u32.to_le_bytes());
        within.extend(5u32.to_le_bytes());
        within.extend(b"PARIS");
        keep(&within, &|r| {
            r[1] == cell("PARIS") || r[1].as_ref().is_none_or(Vec::is_empty)
        });
        // Between, finer than the column, and one end open; and with "or".
        let between = |a: &str, b: &str| {
            let mut p = vec![
                6,
                2,
                0,
                0,
                0,
                u8::from(!a.is_empty()) | u8::from(!b.is_empty()) << 1,
            ];
            for s in [a, b] {
                if !s.is_empty() {
                    p.extend((s.len() as u32).to_le_bytes());
                    p.extend(s.as_bytes());
                }
            }
            p
        };
        keep(&between("-10.005", "250.019"), &|r| {
            hundredths(r[2].as_ref()).is_some_and(|v| (-1000..=25_001).contains(&v))
        });
        let mut both = between("900", "");
        both.extend(text_op(1, 1, 0, "z"));
        both.extend([2, 2, 0, 0, 0]);
        keep(&both, &|r| {
            hundredths(r[2].as_ref()).is_some_and(|v| v >= 90_000)
                || r[1].as_ref().is_some_and(|c| low(c).starts_with('z'))
        });
        keep(&[7, 2, 0, 0, 0], &|r| r[2].is_none() || r[2] == cell("-"));
        keep(&[8, 2, 0, 0, 0], &|r| r[2] == cell("n/a"));
        keep(&[1, 0, 0, 0, 0], &|_| true);
        keep(&[2, 0, 0, 0, 0], &|_| false);
    }
}

#[test]
fn bad_programs_are_refused() {
    let t = table(&rows(&[&["a", "b"]]));
    let mut rng = Rng(6);
    for p in [
        &b""[..],
        &[3],
        &[1, 1, 0, 0, 0],
        &[7, 9, 0, 0, 0],
        &[7, 0, 0, 0, 0, 7, 0, 0, 0, 0],
        &[99],
        &[6, 0, 0, 0, 0, 0],
    ] {
        // The last is a range on a column without values: it is refused when
        // it has bounds, and here when it runs.
        if let Ok(p) = Program::new(p, &t) {
            assert_eq!(p.run(&t, 0).err(), Some(Error::BadProgram));
        }
    }
    for _ in 0..200_000 {
        let n = rng.below(24);
        let p: Vec<u8> = (0..n)
            .map(|_| {
                if rng.below(3) == 0 {
                    rng.next() as u8
                } else {
                    rng.below(9) as u8
                }
            })
            .collect();
        if let Ok(p) = Program::new(&p, &t) {
            let _ = p.run(&t, 0);
        }
    }
}

#[test]
fn different_values_counts_and_mapping() {
    let mut rng = Rng(7);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &table(&rows));
        for c in 0..4 {
            let mut want: std::collections::HashMap<Vec<u8>, u32> = Default::default();
            for i in 0..t.rows() {
                if let Some(v) = rows[t.id(i)][c].as_ref().filter(|v| !v.is_empty()) {
                    *want.entry(v.clone()).or_default() += 1;
                }
            }
            let Output::Distinct(d) = Job::new(DistinctWork::new(&t, c, None).unwrap())
                .run()
                .unwrap()
                .0
            else {
                panic!()
            };
            assert_eq!(d.len(), want.len());
            for k in 0..d.len() {
                assert_eq!(want[d.value(k)], d.count(k));
                assert_eq!(d.find(d.value(k)), Some(k));
            }
            let Output::Distinct(top) = Job::new(DistinctWork::new(&t, c, Some(3)).unwrap())
                .run()
                .unwrap()
                .0
            else {
                panic!()
            };
            let mut counts: Vec<u32> = want.values().copied().collect();
            counts.sort_unstable_by(|a, b| b.cmp(a));
            counts.truncate(3);
            assert_eq!(
                (0..top.listed()).map(|k| top.count(k)).collect::<Vec<_>>(),
                counts
            );
            // Every value turned round.
            let to: Vec<Vec<u8>> = (0..d.len())
                .map(|k| d.value(k).iter().rev().copied().collect())
                .collect();
            let (m, _) = run(Job::new(Change::map(&t, c, Rc::new(d), to).unwrap()));
            for i in 0..t.rows() {
                let old = rows[t.id(i)][c].clone().map(|mut v| {
                    v.reverse();
                    v
                });
                assert_eq!(m.cols[c].text.get(m.id(i)), old.as_deref());
            }
        }
    }
}

fn twin(
    t: &Table,
    rows: &Rows,
    c: usize,
    got: (Table, u64),
    f: impl Fn(&Option<Vec<u8>>) -> Option<Vec<u8>>,
) {
    let mut n = 0;
    for i in 0..t.rows() {
        let old = &rows[t.id(i)][c];
        let want = f(old);
        n += u64::from(want != *old);
        assert_eq!(
            got.0.cols[c].text.get(got.0.id(i)),
            want.as_deref(),
            "{old:?}"
        );
    }
    assert_eq!(got.1, n);
}

fn full(v: String) -> Option<Vec<u8>> {
    (!v.is_empty()).then(|| v.into_bytes())
}

#[test]
fn cleaning_matches_plain_twins() {
    let mut rng = Rng(8);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &table(&rows));
        let s = |v: &Vec<u8>| String::from_utf8(v.clone()).unwrap();
        let empty = |c: &Option<Vec<u8>>| c.as_ref().is_none_or(Vec::is_empty);
        for c in [1, 3] {
            twin(
                &t,
                &rows,
                c,
                run(Job::new(
                    Change::replace(&t, &[c], b"-", b"", false, true).unwrap(),
                )),
                |o| {
                    o.as_ref().and_then(|v| {
                        if s(v).contains('-') {
                            full(s(v).replace('-', ""))
                        } else {
                            o.clone()
                        }
                    })
                },
            );
            twin(
                &t,
                &rows,
                c,
                run(Job::new(
                    Change::replace(&t, &[c], b"OSLO", b"Bergen", false, false).unwrap(),
                )),
                |o| {
                    o.as_ref().map(|v| {
                        s(v).replace("Oslo", "Bergen")
                            .replace("oslo", "Bergen")
                            .into_bytes()
                    })
                },
            );
            twin(
                &t,
                &rows,
                c,
                run(Job::new(
                    Change::replace(&t, &[c], "ZÜRICH".as_bytes(), b"Z", true, false).unwrap(),
                )),
                |o| {
                    o.as_ref().map(|v| {
                        if low(v) == "zürich" {
                            b"Z".to_vec()
                        } else {
                            v.clone()
                        }
                    })
                },
            );
            twin(
                &t,
                &rows,
                c,
                run(Job::new(Change::trim(&t, &[c], true).unwrap())),
                |o| {
                    o.as_ref()
                        .map(|v| s(v).trim().replace("  ", " ").into_bytes())
                },
            );
            twin(
                &t,
                &rows,
                c,
                run(Job::new(Change::fill(&t, &[c], b"?").unwrap())),
                |o| if empty(o) { cell("?") } else { o.clone() },
            );
        }
        // Fill from above, in the table's order.
        let (got, filled) = run(Job::new(FillDown::new(&t, &[1]).unwrap()));
        let mut above: Option<Vec<u8>> = None;
        let mut k = 0;
        for i in 0..t.rows() {
            let old = &rows[t.id(i)][1];
            if !empty(old) {
                above = old.clone();
            } else if above.is_some() {
                k += 1;
            }
            let want = if empty(old) && above.is_some() {
                above.clone()
            } else {
                old.clone()
            };
            assert_eq!(got.cols[1].text.get(got.id(i)), want.as_deref());
        }
        assert_eq!(filled, k);
        // Split and merge.
        let (got, _) = run(Job::new(
            Split::new(&t, 1, Cut::At(b"-".to_vec()), 2).unwrap(),
        ));
        assert_eq!(got.cols.len(), 6);
        for i in 0..t.rows() {
            let old = rows[t.id(i)][1].clone().map(|v| s(&v));
            let (a, b) = match &old {
                Some(v) => v.split_once('-').map_or((full(v.clone()), None), |(a, b)| {
                    (full(a.into()), full(b.into()))
                }),
                None => (None, None),
            };
            assert_eq!(got.cols[4].text.get(got.id(i)), a.as_deref());
            assert_eq!(got.cols[5].text.get(got.id(i)), b.as_deref());
        }
        for skip in [false, true] {
            let (got, _) = run(Job::new(Merge::new(&t, &[1, 3], b" / ", skip).unwrap()));
            for i in 0..t.rows() {
                let r = &rows[t.id(i)];
                let parts: Vec<String> = [&r[1], &r[3]]
                    .iter()
                    .map(|c| c.as_ref().map(s).unwrap_or_default())
                    .filter(|p| !(skip && p.is_empty()))
                    .collect();
                let want = if parts.iter().all(String::is_empty) {
                    None
                } else {
                    full(parts.join(" / "))
                };
                assert_eq!(got.cols[4].text.get(got.id(i)), want.as_deref());
            }
        }
    }
    let t = table(&rows(&[&["ÅÄÖabc"], &["Å"], &["\0"]]));
    let (got, n) = run(Job::new(
        Split::new(&t, 0, Cut::Places(vec![2, 4]), 3).unwrap(),
    ));
    assert_eq!(
        back(&got.pick(&[1, 2, 3]).unwrap()),
        common::rows(&[&["ÅÄ", "Öa", "bc"], &["Å", "\0", "\0"], &["\0", "\0", "\0"]])
    );
    assert_eq!(n, 1);
}

#[test]
fn copies_go_by_value_or_text() {
    let mut rng = Rng(9);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &money(&table(&rows)));
        for (last, loose) in [(false, false), (true, false), (false, true)] {
            let key = |i: u32| {
                [1, 3].map(|c| {
                    let v = rows[i as usize][c].clone().unwrap_or_default();
                    if loose {
                        low(String::from_utf8(v).unwrap().trim().as_bytes()).into_bytes()
                    } else {
                        v
                    }
                })
            };
            let mut ids: Vec<u32> = (0..t.rows()).map(|i| t.id(i) as u32).collect();
            if last {
                ids.reverse();
            }
            let mut seen = std::collections::HashSet::new();
            ids.retain(|&i| seen.insert(key(i)));
            if last {
                ids.reverse();
            }
            let (got, gone) = run(Job::new(Dedupe::new(&t, &[1, 3], last, loose).unwrap()));
            assert_eq!(**got.view.as_ref().unwrap(), ids);
            assert_eq!(gone as usize, t.rows() - ids.len());
        }
    }
    let t = typed(
        &table(&rows(&[
            &["1.0"],
            &["1.00"],
            &["x"],
            &["1"],
            &["x"],
            &["\0"],
            &[""],
        ])),
        0,
        ReadSpec::number(b'.', 0),
    );
    let (got, _) = run(Job::new(Dedupe::new(&t, &[0], false, false).unwrap()));
    assert_eq!(**got.view.as_ref().unwrap(), [0, 2, 5]);
}

#[test]
fn edits_need_the_old_cell() {
    let t = table(&rows(&[&["a", "b"], &["\0", "d"]]));
    let h = |s: Option<&str>| table::hash::cell(s.map(str::as_bytes));
    let edit = |row, col, was, text: Option<&str>| Edit {
        row,
        col,
        was,
        text: text.map(|s| s.as_bytes().to_vec()),
    };
    let (got, n) = set_cells(
        &t,
        &[
            edit(0, 0, h(Some("a")), Some("A")),
            edit(0, 0, h(Some("A")), Some("AA")),
            edit(1, 0, h(None), Some("new")),
            edit(1, 1, h(Some("other")), Some("no")),
            edit(0, 1, h(Some("b")), None),
            edit(9, 1, h(None), Some("no row")),
        ],
    )
    .unwrap();
    assert_eq!(n, 4);
    assert_eq!(back(&got), rows(&[&["AA", "\0"], &["new", "d"]]));
    // The hash is part of saved projects: it must not change.
    assert_eq!(h(Some("a")), 0x082f4307b4e8c4d7);
    assert_eq!(h(None), 0xaf63bd4c8601b7df);
    let (got, n) = drop_rows(&t, &[0, 7]).unwrap();
    assert_eq!((back(&got), n), (rows(&[&["\0", "d"]]), 1));
    assert_ne!(rows_hash(&t, &[0]), rows_hash(&t, &[1]));
    assert_ne!(
        rows_hash(&table(&rows(&[&["ab", "c"]])), &[0]),
        rows_hash(&table(&rows(&[&["a", "bc"]])), &[0])
    );
}

#[test]
fn summaries_are_exact() {
    let mut rng = Rng(10);
    for n in sizes() {
        let rows = random(&mut rng, n);
        let t = shuffled(&mut rng, &money(&table(&rows)));
        let v: Vec<i64> = (0..t.rows())
            .filter_map(|i| hundredths(rows[t.id(i)][2].as_ref()))
            .collect();
        let s = json(Job::new(Stats::new(&t, &[2], 0, usize::MAX).unwrap()));
        let has = |name: &str, want: String| {
            assert!(
                s.contains(&format!("\"{name}\":\"{want}\"")),
                "{name} {want} in {s}"
            )
        };
        if v.is_empty() {
            assert!(!s.contains("sum"));
            continue;
        }
        let d = |x: i128| table::number::decimal(x, 2);
        has("sum", d(v.iter().map(|&x| i128::from(x)).sum()));
        has("min", d((*v.iter().min().unwrap()).into()));
        has("max", d((*v.iter().max().unwrap()).into()));
    }
    // A million cents add up exactly.
    let c: Rows = (0..100_000).map(|_| vec![cell("0.10")]).collect();
    let t = typed(&table(&c), 0, ReadSpec::number(b'.', 0));
    let s = json(Job::new(Stats::new(&t, &[0], 0, usize::MAX).unwrap()));
    assert!(
        s.contains("\"sum\":\"10000\"") && s.contains("\"mean\":\"0.1\""),
        "{s}"
    );
}

#[test]
fn finds_both_ways_and_round() {
    let t = table(&rows(&[&["Anna", "x"], &["b", "ANNA"], &["c", "d"]]));
    let at = |from, back| {
        json(Job::new(
            Find::new(&t, &[0, 1], b"anna", from, back).unwrap(),
        ))
    };
    assert_eq!(at(0, false), "{\"row\":0,\"col\":0}");
    assert_eq!(at(1, false), "{\"row\":1,\"col\":1}");
    assert_eq!(at(4, false), "{\"row\":0,\"col\":0}");
    assert_eq!(at(2, true), "{\"row\":0,\"col\":0}");
    assert_eq!(at(5, true), "{\"row\":1,\"col\":1}");
    assert_eq!(
        json(Job::new(Find::new(&t, &[0, 1], b"zz", 0, false).unwrap())),
        "null"
    );
}

#[test]
fn exact_and_approximate_columns() {
    let t = table(&rows(&[
        &["1.005", "1.5e-12", "9223372036854775807"],
        &["-2", "2.5", "1"],
    ]));
    let a = typed(&t, 0, ReadSpec::number(b'.', 0));
    assert_eq!(exact(&a, 0), (vec![1005, -2000], 3));
    let b = typed(&t, 1, ReadSpec::number(b'.', 0));
    assert!(
        matches!(&b.cols[1].values.as_ref().unwrap().data, table::Data::Approx(v) if v[..] == [1.5e-12, 2.5])
    );
    let c = typed(&t, 2, ReadSpec::number(b'.', 0));
    assert!(matches!(
        &c.cols[2].values.as_ref().unwrap().data,
        table::Data::Approx(_)
    ));
}

#[test]
fn characters_come_with_their_marks() {
    let t = table(&rows(&[&["aA1"], &["a\u{30a}é"], &["é"]]));
    assert_eq!(
        json(Job::new(Characters::new(&t, 0).unwrap())),
        "[\"1\",\"A\",\"a\",\"a\u{30a}\",\"é\"]"
    );
}

#[test]
fn windows() {
    let t = typed(
        &table(&rows(&[&["1.50", "ÅÄÖ"], &["x", "\0"]])),
        0,
        ReadSpec::number(b'.', 0),
    );
    let mut b = Vec::new();
    window(&t, &[1, 0], 0, 9, 3, &mut b).unwrap();
    let head = |x: u32| x.to_le_bytes();
    let want = [
        &head(FLAG_CUT | 2)[..],
        "Å".as_bytes(),
        &head(FLAG_CUT | 3),
        b"1.5",
        &head(FLAG_MISSING),
        &head(FLAG_PROBLEM | 1),
        b"x",
    ]
    .concat();
    assert_eq!(b, want);
    ops_typed(&t);
}

fn ops_typed(t: &Table) {
    let mut b = Vec::new();
    table::ops::typed(t, &[0], 0, 2, &mut b).unwrap();
    assert_eq!(
        b,
        [
            &(2u32 << 24 | 4).to_le_bytes()[..],
            b"1.50",
            &(6u32 << 24 | 1).to_le_bytes(),
            b"x"
        ]
        .concat()
    );
}

/// Random numbers, dates and junk through every reading: no panic, and what
/// a reading takes it gives back in canonical form that reads the same.
#[test]
fn readers_survive_anything() {
    let mut rng = Rng(11);
    const BITS: &[&str] = &[
        "0",
        "1",
        "9",
        "12",
        "2026",
        "00",
        ".",
        ",",
        " ",
        "'",
        "-",
        "+",
        "/",
        ":",
        "T",
        "Z",
        "e",
        "E",
        "%",
        "(",
        ")",
        "$",
        "€",
        "kr",
        "\u{a0}",
        "\u{2212}",
        "\u{202f}",
        "mar",
        "MARS",
        "AM",
        "pm",
        "é",
        "\u{1f34b}",
        "999999999999",
    ];
    let months = Months(vec![(b"mar".to_vec(), 3), (b"mars".to_vec(), 3)]);
    let mut taken = 0;
    for _ in 0..400_000 {
        let n = rng.below(9) + 1;
        let mut s: Vec<u8> = (0..n).flat_map(|_| rng.pick(BITS).bytes()).collect();
        if rng.below(10) == 0 {
            let k = rng.below(s.len());
            s[k] = rng.next() as u8;
        }
        formula_like(&s);
        for mark in *b".," {
            for group in [0, b' ', b'\'', if mark == b'.' { b',' } else { b'.' }] {
                let spec = ReadSpec::number(mark, group);
                let mut out = Vec::new();
                if spec.canonical(&s, &mut out) {
                    taken += 1;
                    // JSON's own grammar, near enough: Rust's float parser.
                    let v: f64 = std::str::from_utf8(&out).unwrap().parse().unwrap();
                    let mut d = table::number::Digits::default();
                    table::number::parse(&s, mark, group, false, &mut d).unwrap();
                    assert!(
                        v == d.approx() || (v - d.approx()).abs() <= v.abs() * 1e-15,
                        "{:?}",
                        String::from_utf8_lossy(&s)
                    );
                    if let Some((m, sc)) = d.exact() {
                        assert_eq!(
                            table::number::decimal(m.into(), sc).parse::<f64>().unwrap(),
                            v
                        );
                    }
                }
            }
        }
        for order in [
            Order::Ymd,
            Order::Dmy,
            Order::Mdy,
            Order::Excel1900,
            Order::Excel1904,
        ] {
            for strict in [true, false] {
                if let Some(m) = table::date::parse(&s, order, &months, strict) {
                    taken += 1;
                    let mut iso = Vec::new();
                    table::date::iso_time(
                        i64::from(m.days) * 86_400_000 + i64::from(m.ms),
                        m.offset,
                        &mut iso,
                    );
                    let again = table::date::parse(&iso, Order::Ymd, &months, true).unwrap();
                    assert_eq!(
                        (again.days, again.ms, again.offset),
                        (m.days, m.ms, m.offset)
                    );
                }
            }
        }
    }
    assert!(taken > 10_000, "{taken}");
    // Very long ones cost no more than their length.
    for s in [
        "9".repeat(1 << 20),
        "(".repeat(1 << 20),
        "1,".repeat(1 << 19),
        "$".repeat(1 << 20),
    ] {
        assert!(!ReadSpec::number(b'.', b',').canonical(s.as_bytes(), &mut Vec::new()));
        assert!(table::date::parse(s.as_bytes(), Order::Dmy, &months, false).is_none());
    }
}

/// `readings.tsv`, which the LimeKit side tests too: a column and what it
/// is guessed to be.
#[test]
fn readings_fixture() {
    let f = include_str!("fixtures/readings.tsv");
    let mut n = 0;
    for line in f.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let p: Vec<&str> = line.split('\t').collect();
        let [name, hints, want, cells] = p[..] else {
            panic!("{line}")
        };
        let col: Rows = cells
            .split('¦')
            .map(|c| vec![if c == "∅" { None } else { cell(c) }])
            .collect();
        let t = table(&col);
        let list = |s: &str| {
            s.split(' ')
                .map(|w| w.as_bytes().to_vec())
                .collect::<Vec<_>>()
        };
        let h = Hints {
            comma: hints.contains("comma"),
            month_first: hints.contains("month"),
            months: Months(vec![
                (b"mar".to_vec(), 3),
                (b"mars".to_vec(), 3),
                ("août".into(), 8),
                (b"aug".to_vec(), 8),
            ]),
            blanks: list("N/A n/a #N/A NULL null - – ?"),
            pairs: list("true yes ja oui sí y")
                .into_iter()
                .zip(list("false no nej non no n"))
                .collect(),
        };
        let g = json(Job::new(GuessWork::new(&t, 0, h).unwrap()));
        let field = |k: &str| {
            let at = g
                .find(&format!("\"{k}\":"))
                .unwrap_or_else(|| panic!("{k} in {g}"))
                + k.len()
                + 3;
            let s = &g[at..];
            match s.strip_prefix('"') {
                Some(s) => s[..s.find('"').unwrap()].to_string(),
                None => s[..s.find([',', '}']).unwrap()].to_string(),
            }
        };
        for w in want.split(' ') {
            let (k, v) = w.split_once('=').unwrap();
            let got = match k {
                "mark" | "group" => field(k)
                    .parse::<u8>()
                    .map(|b| {
                        if b == 0 {
                            "none".into()
                        } else if b == b' ' {
                            "space".into()
                        } else {
                            (b as char).to_string()
                        }
                    })
                    .unwrap(),
                _ => field(k),
            };
            assert_eq!(got, v, "{name}: {k} in {g}");
        }
        n += 1;
    }
    assert!(n >= 40, "{n}");
}

#[test]
fn guess_and_read_agree() {
    // A guess that finds a type fits every cell: reading leaves no problems.
    let mut rng = Rng(12);
    for _ in 0..3000 {
        let kind = rng.below(4);
        let n = rng.below(12) + 1;
        let col: Rows = (0..n)
            .map(|_| {
                let (a, b, c) = (rng.below(31) + 1, rng.below(12) + 1, rng.below(99));
                vec![cell(&match kind {
                    0 => format!("{a}.{b}.{:02}", c),
                    1 => format!("{b:02}/{a:02}/20{c:02}"),
                    2 => format!("{},{:03}", a, c),
                    _ => format!("{}{a}", ["", "-", "$"][rng.below(3)]),
                })]
            })
            .collect();
        let t = table(&col);
        let g = json(Job::new(GuessWork::new(&t, 0, Hints::default()).unwrap()));
        let has = |s: &str| g.contains(s);
        let mut spec = if has("\"kind\":\"number\"") {
            let mark = if has("\"mark\":44") { b',' } else { b'.' };
            let group = b",. '"
                .iter()
                .copied()
                .find(|b| has(&format!("\"group\":{b},")))
                .unwrap_or(0);
            ReadSpec::number(mark, group)
        } else if has("\"kind\":\"date\"") {
            ReadSpec::new(Kind::Date)
        } else {
            continue;
        };
        spec.order = if has("\"dmy\"") {
            Order::Dmy
        } else if has("\"mdy\"") {
            Order::Mdy
        } else {
            Order::Ymd
        };
        let r = typed(&t, 0, spec);
        assert!(
            !r.cols[0].values.as_ref().unwrap().problem.any(),
            "{g} {:?}",
            back(&t)
        );
    }
}

/// Few values, each in many rows, over several chunks: the count of the
/// first one alone must not end the search.
#[test]
fn guesses_with_many_rows() {
    for (cells, want) in [
        (["4", "5", "1"], "\"kind\":\"number\""),
        (
            ["03/04/2026", "05/04/2026", "31/12/2026"],
            "\"order\":\"dmy\"",
        ),
        (["Oslo", "Paris", "5"], "\"near\":\"text\""),
    ] {
        let col: Rows = (0..150_000).map(|i| vec![cell(cells[i % 3])]).collect();
        let g = json(Job::new(
            GuessWork::new(&table(&col), 0, Hints::default()).unwrap(),
        ));
        assert!(g.contains(want), "{g}");
    }
}

/// `collation.tsv`: weights LimeKit made from the browser's collator, and
/// words in the collator's order.
#[test]
fn weights_give_the_collators_order() {
    let f = include_str!("fixtures/collation.tsv");
    let mut n = 0;
    for line in f.lines().filter(|l| !l.starts_with('#')) {
        let p: Vec<&str> = line.split('\t').collect();
        let [lang, weights, words] = p[..] else {
            panic!("{line}")
        };
        let mut w: Vec<u8> = Vec::new();
        let list: Vec<&str> = weights.split(' ').collect();
        w.extend((list.len() as u32).to_le_bytes());
        for e in list {
            // The character may be a colon itself: weights have none.
            let (text, ws) = e.rsplit_once(':').unwrap();
            w.extend((text.len() as u32).to_le_bytes());
            w.extend(text.as_bytes());
            let ws: Vec<&str> = ws.split(';').filter(|s| !s.is_empty()).collect();
            w.extend((ws.len() as u32).to_le_bytes());
            for x in ws.iter().flat_map(|x| x.split(',')) {
                w.extend(x.parse::<u32>().unwrap().to_le_bytes());
            }
        }
        let weights = table::sort::Weights::from_wire(&mut table::wire::Wire::new(&w)).unwrap();
        let words: Vec<&str> = words.split(' ').collect();
        for (i, a) in words.iter().enumerate() {
            for b in &words[i + 1..] {
                assert_ne!(
                    weights.compare(a, b),
                    std::cmp::Ordering::Greater,
                    "{lang}: {a} {b}"
                );
            }
        }
        // And through the sort itself, from the wrong end.
        let col: Rows = words.iter().rev().map(|w| vec![cell(w)]).collect();
        let keys = vec![Key {
            col: 0,
            desc: false,
            weights: Some(Rc::new(weights)),
        }];
        let (got, _) = run(Job::new(Sort::new(&table(&col), keys).unwrap()));
        let got: Vec<String> = back(&got)
            .into_iter()
            .map(|mut r| String::from_utf8(r[0].take().unwrap()).unwrap())
            .collect();
        assert_eq!(got, words, "{lang}");
        n += 1;
    }
    assert!(n >= 15);
}
