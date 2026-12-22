//! Joins, stacks and groups against plain twins on random tables big enough
//! to cross chunks.

mod common;
use common::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use table::group::{Figure, Group, Part};
use table::join::{Check, Join, Keep, Like, Stack, Under};
use table::number::mean;
use table::{Error, Job, Kind, ReadSpec, Table, date::Order};

type Cell = Option<Vec<u8>>;

/// key text, number, date, label: keys repeat, vary in case, spaces, zeros.
fn random(rng: &mut Rng, n: usize, keys: usize) -> Rows {
    (0..n)
        .map(|i| {
            let k = rng.below(keys);
            let key = match rng.below(14) {
                0 => None,
                1 => cell(""),
                2 => cell(&format!(" K{k}")),
                3 => cell(&format!("k{k}")),
                4 => cell(&format!("{k}")),
                5 => cell(&format!("{k:06}")),
                _ => cell(&format!("K{k}")),
            };
            let number = match rng.below(9) {
                0 => None,
                1 => cell("n/a"),
                2 => cell(&format!("{k}")),
                3 => cell(&format!("{k}.0")),
                _ => cell(&format!("{k}.{:02}", rng.below(4) * 25)),
            };
            let date = match rng.below(9) {
                0 => None,
                1 => cell("soon"),
                _ => cell(&format!(
                    "20{:02}-{:02}-{:02}",
                    20 + k % 7,
                    1 + k % 12,
                    1 + k % 28
                )),
            };
            vec![key, number, date, cell(&format!("r{i}"))]
        })
        .collect()
}

fn typed_all(rows: &Rows) -> Table {
    let t = typed(&table(rows), 1, ReadSpec::number(b'.', 0));
    let mut d = ReadSpec::new(Kind::Date);
    d.order = Order::Ymd;
    typed(&t, 2, d)
}

fn shuffled(rng: &mut Rng, t: &Table) -> Table {
    let mut v: Vec<u32> = (0..t.base as u32).filter(|_| rng.below(5) > 0).collect();
    for i in (1..v.len()).rev() {
        v.swap(i, rng.below(i + 1));
    }
    t.with_view(v)
}

fn number(t: &str) -> Option<String> {
    let s = t.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let (w, f) = s.split_once('.').unwrap_or((s, ""));
    Some(format!(
        "#{}.{}",
        w.trim_start_matches('0'),
        f.trim_end_matches('0')
    ))
}

/// A cell's key, as plainly as it can be said.
fn plain(c: &Cell, col: usize, like: Like) -> Option<String> {
    let t = String::from_utf8(c.clone()?).unwrap();
    if t.is_empty() {
        return None;
    }
    if (col == 1 || like.numbers)
        && col < 2
        && let Some(n) = number(&t)
    {
        return Some(n);
    }
    Some(if like.loose {
        t.trim().to_lowercase()
    } else {
        t
    })
}

const LIKES: [Like; 4] = [
    Like {
        loose: false,
        numbers: false,
    },
    Like {
        loose: true,
        numbers: false,
    },
    Like {
        loose: false,
        numbers: true,
    },
    Like {
        loose: true,
        numbers: true,
    },
];

#[test]
fn joins_match_a_plain_twin() {
    let mut rng = Rng(71);
    for (n, m, keys) in [
        (0, 5, 3),
        (5, 0, 3),
        (1, 1, 1),
        (900, 300, 200),
        (140_000, 70_000, 60_000),
    ] {
        let (mut a, mut b) = (random(&mut rng, n, keys), random(&mut rng, m, keys));
        // Thousands of the same word on both sides would make millions of pairs.
        for (i, r) in a.iter_mut().chain(&mut b).enumerate() {
            if n > 1000 && r[1].as_deref() == Some(b"n/a") {
                r[1] = cell(&format!("n/a {}", i % 9000));
            }
        }
        let (l, r) = (
            shuffled(&mut rng, &typed_all(&a)),
            shuffled(&mut rng, &typed_all(&b)),
        );
        for (x, on) in [vec![0], vec![1], vec![2], vec![0, 1]]
            .into_iter()
            .enumerate()
        {
            for like in LIKES {
                // Few different dates: every match would make a hundred million rows.
                if n > 1000 && (on == [2] || (x + usize::from(like.loose)) % 2 == 1) {
                    continue;
                }
                let key = |row: &Vec<Cell>| -> Option<Vec<String>> {
                    on.iter().map(|&c| plain(&row[c], c, like)).collect()
                };
                let mut there: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
                for i in 0..r.rows() {
                    if let Some(k) = key(&b[r.id(i)]) {
                        there.entry(k).or_default().push(r.id(i));
                    }
                }
                let hits: Vec<Vec<usize>> = (0..l.rows())
                    .map(|i| {
                        key(&a[l.id(i)])
                            .and_then(|k| there.get(&k).cloned())
                            .unwrap_or_default()
                    })
                    .collect();
                let pairs: Vec<(usize, usize)> = on.iter().map(|&c| (c, c)).collect();

                let said = json(Job::new(
                    Check::new(&l, &r, &pairs, &[like, LIKES[3]]).unwrap(),
                ));
                let matched = hits.iter().filter(|h| !h.is_empty()).count();
                let blank = (0..l.rows())
                    .filter(|&i| key(&a[l.id(i)]).is_none())
                    .count();
                let all: usize = hits.iter().map(Vec::len).sum();
                let met: HashSet<usize> = hits.iter().flatten().copied().collect();
                let twice: HashSet<usize> =
                    hits.iter().filter(|h| h.len() > 1).map(|h| h[0]).collect();
                let want = format!(
                    "{{\"rows\":{},\"matched\":{matched},\"blank\":{blank},\"pairs\":{all},\"repeats\":{},\"most\":{},\"unmet\":{},",
                    l.rows(),
                    twice.len(),
                    hits.iter()
                        .map(Vec::len)
                        .filter(|&n| n > 1)
                        .max()
                        .unwrap_or(0),
                    r.rows() - met.len(),
                );
                assert!(said.starts_with(&want), "{on:?} {like:?}\n{said}\n{want}");

                for (keep, every) in [
                    (Keep::Left, false),
                    (Keep::Left, true),
                    (Keep::Inner, false),
                    (Keep::Inner, true),
                    (Keep::Unmatched, false),
                    (Keep::Full, false),
                    (Keep::Full, true),
                ] {
                    let j =
                        Join::new(&l, &r, &pairs, like, keep, every, &[3, 1], usize::MAX).unwrap();
                    let (got, count) = run(Job::new(j));
                    assert_eq!(count as usize, matched);
                    let mut want: Rows = Vec::new();
                    let bring = |i: Option<usize>| {
                        i.map_or(vec![None, None], |i| vec![b[i][3].clone(), b[i][1].clone()])
                    };
                    for (i, h) in hits.iter().enumerate() {
                        let mine = &a[l.id(i)];
                        let some: Vec<Option<usize>> = match (keep, h.len()) {
                            (Keep::Unmatched, 0) => {
                                want.push(mine.clone());
                                continue;
                            }
                            (Keep::Unmatched, _) | (Keep::Inner, 0) => continue,
                            (_, 0) => vec![None],
                            _ if every => h.iter().map(|&x| Some(x)).collect(),
                            _ => vec![Some(h[0])],
                        };
                        for s in some {
                            want.push([mine.clone(), bring(s)].concat());
                        }
                    }
                    if keep == Keep::Full {
                        for id in (0..r.rows()).map(|i| r.id(i)).filter(|i| !met.contains(i)) {
                            let mut mine: Vec<Cell> = vec![None; 4];
                            for &c in &on {
                                mine[c] = b[id][c].clone();
                            }
                            want.push([mine, bring(Some(id))].concat());
                        }
                    }
                    assert_eq!(back(&got), want, "{on:?} {like:?} {keep:?} {every}");
                    // What was brought came with its values.
                    if keep != Keep::Unmatched {
                        let c = &got.cols[5];
                        let v = c.values.as_ref().unwrap();
                        for i in (0..got.rows()).step_by(97) {
                            let id = got.id(i);
                            let t = c.text.get(id);
                            assert_eq!(v.blank.get(id), t.is_none());
                            assert_eq!(v.problem.get(id), t.is_some_and(|t| t.starts_with(b"n/a")));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_join_too_large_is_refused_before_it_is_made() {
    let rows: Rows = (0..5000).map(|_| vec![cell("x")]).collect();
    let t = table(&rows);
    let new = |most| {
        Join::new(
            &t,
            &t,
            &[(0, 0)],
            Like::default(),
            Keep::Left,
            true,
            &[0],
            most,
        )
        .unwrap()
    };
    assert_eq!(Job::new(new(20_000_000)).run().err(), Some(Error::TooLarge));
    let once = Join::new(
        &t,
        &t,
        &[(0, 0)],
        Like::default(),
        Keep::Left,
        false,
        &[0],
        5000,
    )
    .unwrap();
    assert_eq!(run(Job::new(once)).0.rows(), 5000);
}

#[test]
fn what_looks_alike_is_counted_and_not_matched() {
    let l = table(&rows(&[
        &["00123"],
        &["ab "],
        &["123"],
        &["\0"],
        &["1E2"],
        &["9.0"],
    ]));
    let r = table(&rows(&[&["123"], &["AB"], &["100"], &["9"]]));
    let said = json(Job::new(
        Check::new(&l, &r, &[(0, 0)], &LIKES[..3]).unwrap(),
    ));
    assert_eq!(
        said,
        "{\"rows\":6,\"matched\":1,\"blank\":1,\"pairs\":1,\"repeats\":0,\"most\":0,\"unmet\":3,\"repeatAt\":[],\"missAt\":[0, 1, 4, 5],\"others\":[{\"more\":1,\"at\":[[1,1]]},{\"more\":2,\"at\":[[0,0],[5,3]]}]}"
    );
}

#[test]
fn long_numbers_and_marks_compare_by_value() {
    let a = typed(
        &table(&rows(&[&["1.234,50"], &["12345678901234567890"], &["(5)"]])),
        0,
        ReadSpec::number(b',', b'.'),
    );
    let b = typed(
        &table(&rows(&[
            &["1234.5"],
            &["12345678901234567890.0"],
            &["-5"],
            &["12345678901234567891"],
        ])),
        0,
        ReadSpec::number(b'.', 0),
    );
    let (got, n) = run(Job::new(
        Join::new(
            &a,
            &b,
            &[(0, 0)],
            Like::default(),
            Keep::Left,
            true,
            &[0],
            99,
        )
        .unwrap(),
    ));
    assert_eq!(n, 3);
    assert_eq!(
        back(&got)
            .into_iter()
            .map(|r| r[1].clone())
            .collect::<Vec<_>>(),
        [cell("1234.5"), cell("12345678901234567890.0"), cell("-5")]
    );
}

#[test]
fn stacks_match_a_plain_twin() {
    let mut rng = Rng(72);
    for (n, m, k) in [
        (0, 3, 0),
        (3, 0, 0),
        (0, 0, 0),
        (700, 90_000, 5),
        (140_000, 1000, 70_000),
    ] {
        let (a, b, c) = (
            random(&mut rng, n, 50),
            random(&mut rng, m, 50),
            random(&mut rng, k, 50),
        );
        let (x, y, z) = (typed_all(&a), shuffled(&mut rng, &typed_all(&b)), table(&c));
        for x in [x.clone(), shuffled(&mut rng, &x)] {
            for label in [None, cell("first")] {
                let under = vec![
                    Under {
                        table: y.clone(),
                        from: vec![Some(3), None, Some(0), Some(1), Some(2)],
                        label: b"b".to_vec(),
                    },
                    Under {
                        table: z.clone(),
                        from: vec![None, None, None, None, Some(1)],
                        label: b"c".to_vec(),
                    },
                ];
                let (got, added) = run(Job::new(Stack::new(&x, under, 1, label.clone()).unwrap()));
                assert_eq!(added as usize, y.rows() + z.rows());
                let mut want = back(&x);
                want.iter_mut().for_each(|r| r.resize(4, None));
                want.iter_mut().for_each(|r| r.push(None));
                let mut tags = vec![label.clone(); x.rows()];
                for r in back(&y) {
                    want.push(vec![
                        r[3].clone(),
                        None,
                        r[0].clone(),
                        r[1].clone(),
                        r[2].clone(),
                    ]);
                    tags.push(cell("b"));
                }
                for r in back(&z) {
                    want.push(vec![None, None, None, None, r[1].clone()]);
                    tags.push(cell("c"));
                }
                if label.is_some() {
                    want.iter_mut().zip(tags).for_each(|(r, t)| r.push(t));
                }
                if x.rows() + y.rows() + z.rows() > 0 && !(x.cols.is_empty() && x.rows() > 0) {
                    assert_eq!(back(&got), want);
                }
                assert_eq!(got.rows(), want.len());
            }
        }
    }
}

#[test]
fn groups_match_a_plain_twin() {
    let mut rng = Rng(73);
    for (n, keys) in [(0, 3), (1, 1), (3000, 40), (140_000, 9), (140_000, 50_000)] {
        let a = random(&mut rng, n, keys);
        let t = shuffled(&mut rng, &typed_all(&a));
        let hundredths = |c: &Cell| -> Option<i64> {
            let s = String::from_utf8(c.clone()?).ok()?;
            let (w, f) = s.split_once('.').unwrap_or((&s, "0"));
            Some(w.parse::<i64>().ok()? * 100 + format!("{f:0<2}").parse::<i64>().ok()?)
        };
        let figures = vec![
            (Figure::Rows, 0),
            (Figure::Filled, 1),
            (Figure::Sum, 1),
            (Figure::Average, 1),
            (Figure::Least, 1),
            (Figure::Most, 2),
            (Figure::Different, 0),
            (Figure::Unread, 1),
        ];
        // By the month of the date, then the text.
        let by = vec![(2, Part::Month), (0, Part::All)];
        let (got, unread) = run(Job::new(
            Group::new(&t, by, None, false, figures, false).unwrap(),
        ));
        let mut order: Vec<(Cell, Cell)> = Vec::new();
        let mut groups: HashMap<(Cell, Cell), Vec<usize>> = HashMap::new();
        for id in (0..t.rows()).map(|i| t.id(i)) {
            let month = a[id][2]
                .clone()
                .map(|d| if d.len() == 10 { d[..7].to_vec() } else { d });
            let k = (month, a[id][0].clone().filter(|x| !x.is_empty()));
            groups
                .entry(k.clone())
                .or_insert_with(|| {
                    order.push(k);
                    Vec::new()
                })
                .push(id);
        }
        let want: Rows = order
            .iter()
            .map(|k| {
                let ids = &groups[k];
                let nums: Vec<(i64, usize)> = ids
                    .iter()
                    .filter_map(|&i| Some((hundredths(&a[i][1])?, i)))
                    .collect();
                let sum: i64 = nums.iter().map(|x| x.0).sum();
                let text = |s: String| cell(&s);
                let some = |s: String| if nums.is_empty() { None } else { cell(&s) };
                let most = ids
                    .iter()
                    .filter(|&&i| a[i][2].as_ref().is_some_and(|d| d.len() == 10))
                    .map(|&i| a[i][2].clone().unwrap())
                    .max();
                let different: HashSet<&Cell> = ids
                    .iter()
                    .map(|&i| &a[i][0])
                    .filter(|c| c.as_ref().is_some_and(|c| !c.is_empty()))
                    .collect();
                vec![
                    k.0.clone(),
                    k.1.clone(),
                    text(ids.len().to_string()),
                    text(
                        ids.iter()
                            .filter(|&&i| a[i][1].is_some())
                            .count()
                            .to_string(),
                    ),
                    some(format!("{}.{:02}", sum / 100, sum % 100)),
                    some(mean(i128::from(sum), 2, nums.len().max(1) as u64).unwrap()),
                    nums.iter()
                        .min_by_key(|x| x.0)
                        .and_then(|x| a[x.1][1].clone()),
                    most,
                    text(different.len().to_string()),
                    text(
                        ids.iter()
                            .filter(|&&i| a[i][1].as_deref() == Some(b"n/a"))
                            .count()
                            .to_string(),
                    ),
                ]
            })
            .collect();
        assert_eq!(back(&got), want, "{n} {keys}");
        assert!(unread > 0 || n < 1000);

        // Across: every cell is the group's of both keys, and the total the row's.
        if keys < 100 && n > 1 {
            let g = Group::new(
                &t,
                vec![(0, Part::All)],
                Some((2, Part::Year)),
                true,
                vec![(Figure::Sum, 1), (Figure::Average, 1)],
                false,
            )
            .unwrap();
            let wide = back(&run(Job::new(g)).0);
            let names = back(
                &run(Job::new(
                    Group::new(&t, vec![(2, Part::Year)], None, false, vec![], false).unwrap(),
                ))
                .0,
            );
            let sums = |of: Vec<(usize, Part)>| -> BTreeMap<Vec<Cell>, (Cell, Cell)> {
                let n = of.len();
                let g = Group::new(
                    &t,
                    of,
                    None,
                    false,
                    vec![(Figure::Sum, 1), (Figure::Average, 1)],
                    false,
                )
                .unwrap();
                back(&run(Job::new(g)).0)
                    .into_iter()
                    .map(|r| (r[..n].to_vec(), (r[n].clone(), r[n + 1].clone())))
                    .collect()
            };
            let both = sums(vec![(0, Part::All), (2, Part::Year)]);
            let one = sums(vec![(0, Part::All)]);
            for r in wide {
                let w = names.len();
                assert_eq!(r.len(), 1 + 2 * (w + 1));
                for (i, y) in names.iter().enumerate() {
                    let want = both
                        .get(&vec![r[0].clone(), y[0].clone()])
                        .cloned()
                        .unwrap_or_default();
                    assert_eq!((r[1 + i].clone(), r[2 + w + i].clone()), want);
                }
                let total = &one[&vec![r[0].clone()]];
                assert_eq!((&r[1 + w], &r[2 + 2 * w]), (&total.0, &total.1));
            }
        }
    }
}

#[test]
fn totals_are_exact_where_doubles_are_not() {
    let rows: Rows = (0..100_000)
        .map(|_| vec![cell("0.1"), cell("9007199254740.993")])
        .collect();
    let mut t = table(&rows);
    for c in 0..2 {
        t = typed(&t, c, ReadSpec::number(b'.', 0));
    }
    let g = Group::new(
        &t,
        vec![],
        None,
        false,
        vec![(Figure::Sum, 0), (Figure::Sum, 1)],
        false,
    )
    .unwrap();
    assert_eq!(
        back(&run(Job::new(g)).0),
        [[cell("10000.0"), cell("900719925474099300.000")]]
    );
}

#[test]
fn a_comma_stays_a_comma_and_wrong_figures_are_refused() {
    let t = typed(
        &table(&rows(&[&["1.234,50", "a"], &["0,25", "b"]])),
        0,
        ReadSpec::number(b',', b'.'),
    );
    let g = |f, c| Group::new(&t, vec![], None, false, vec![(f, c)], false);
    assert_eq!(
        back(&run(Job::new(g(Figure::Sum, 0).unwrap())).0),
        [[cell("1234,75")]]
    );
    assert_eq!(g(Figure::Sum, 1).err(), Some(Error::BadOptions));
    assert_eq!(g(Figure::Rows, 9).err(), None);
    assert_eq!(g(Figure::Filled, 9).err(), Some(Error::BadOptions));
}

#[test]
fn loose_groups_are_one_and_called_without_spaces() {
    let mut t = table(&rows(&[
        &[" Oslo", "1"],
        &["OSLO ", "2"],
        &["oslo", "3"],
        &["Zürich", "4"],
        &["ZÜRICH", "5"],
        &["  ", "6"],
        &["\0", "7"],
    ]));
    t = typed(&t, 1, ReadSpec::number(b'.', 0));
    let g = |loose| {
        back(
            &run(Job::new(
                Group::new(
                    &t,
                    vec![(0, Part::All)],
                    None,
                    false,
                    vec![(Figure::Sum, 1)],
                    loose,
                )
                .unwrap(),
            ))
            .0,
        )
    };
    assert_eq!(g(false).len(), 7);
    assert_eq!(
        g(true),
        [
            [cell("Oslo"), cell("6")],
            [cell("Zürich"), cell("9")],
            [None, cell("13")]
        ]
    );
}
