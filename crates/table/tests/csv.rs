//! The CSV reader against files that are hard to read, a plain parser of
//! the same rules, and itself fed in random pieces.

mod common;
use common::*;
use table::csv::{CsvOptions, CsvOut, JsonOut, Reader, Writer, sniff};
use table::{Error, Table};

/// Reads with what the sniffer found, and writes back the same way.
fn same_bytes(b: &[u8]) -> (Vec<u8>, Reader) {
    let s = sniff(b, true);
    let r = read(
        b,
        CsvOptions {
            separator: s.separator,
            cr: s.cr,
            skip: s.skip as u32,
            header: s.header,
            ..CsvOptions::default()
        },
    );
    (again(&r, s.separator, s.header), r)
}

fn again(r: &Reader, separator: u8, header: bool) -> Vec<u8> {
    let t = r.table();
    let n = r.notes();
    let mut names = r.names().to_vec();
    names.resize(t.cols.len(), None);
    let out = CsvOut {
        separator,
        quote_all: n.quoted > 0 && n.unquoted == 0 && n.needless > 0,
        bom: n.bom,
        crlf: n.ends[1] > n.ends[0],
        end_at_end: n.end_at_end,
        header: header.then_some(names),
        guard: false,
        guarded: 0,
    };
    out.check(&t).unwrap();
    Writer::new(t, out).all()
}

#[test]
fn well_formed_files_come_back_byte_for_byte() {
    for f in [
        "a,b,c\n1,2,3\n4,5,6\n",
        "a,b,c\r\n1,2,3\r\n4,5,6",
        "a;b\n1,5;2\n;\n3;\n",
        "a\tb\nx\ty\n",
        "a|b\nx|y\n",
        "\u{feff}name,note\nÅsa,\"said \"\"hi\"\"\"\nBo,\"two\r\nlines\"\n",
        "\"a\",\"b\"\r\n\"1\",\"\"\r\n\"x,y\",\"2\"\r\n",
        "a,a,,b\n1,2,3,4\n",
        "id,v\n007,\n1E5,\"\"\n",
        "name\nAnna\n\nBo\n",
        "a,b\n",
        "a,b",
        "1,2\n3,4\n",
        "a,b\n\"\n\",x\n",
        "a,b\n5\u{0}6,x\n",
    ] {
        let (out, _) = same_bytes(f.as_bytes());
        assert_eq!(
            String::from_utf8_lossy(&out),
            String::from_utf8_lossy(f.as_bytes())
        );
    }
}

#[test]
fn trouble_is_kept_and_counted() {
    // Quotes that open nothing.
    let r = read(
        b"a,b\n5\" pipe,\"x\"y\n\"never closed,2\nz,3\n",
        CsvOptions::default(),
    );
    assert_eq!(
        back(&r.table()),
        rows(&[
            &["5\" pipe", "\"x\"y"],
            &["\"never closed", "2"],
            &["z", "3"]
        ])
    );
    assert_eq!(r.notes().stray_quotes, 2);
    assert_eq!(r.notes().examples[2], [0, 1]);
    // In the last row, at the end of the file.
    let r = read(b"a,b\n1,\"open", CsvOptions::default());
    assert_eq!(back(&r.table()), rows(&[&["1", "\"open"]]));
    // Short and long rows.
    let r = read(b"a,b\n1\n1,2,3,4\n\n5,6\n", CsvOptions::default());
    assert_eq!(
        back(&r.table()),
        rows(&[
            &["1", "\0", "\0", "\0"],
            &["1", "2", "3", "4"],
            &["5", "6", "\0", "\0"]
        ])
    );
    let n = r.notes();
    assert_eq!((n.short_rows, n.long_rows, n.blank_lines), (1, 1, 1));
    // A lone CR is text unless the file has no other line end.
    let r = read(b"a\nx\ry\n", CsvOptions::default());
    assert_eq!(back(&r.table()), rows(&[&["x\ry"]]));
    let (_, r) = same_bytes(b"a,b\r1,2\r3,4\r");
    assert_eq!(back(&r.table()), rows(&[&["1", "2"], &["3", "4"]]));
    // Encodings, NULs.
    let r = read(b"a\nG\xf6teborg\n", CsvOptions::default());
    assert_eq!(r.notes().bad_utf8, Some(3));
    assert_eq!(back(&r.table())[0][0].as_deref(), Some(&b"G\xf6teborg"[..]));
    assert_eq!(read(b"a\n\0\n", CsvOptions::default()).notes().nul_bytes, 1);
    // Empty files.
    for f in [&b""[..], b"\xef\xbb\xbf", b"\n\n\n"] {
        assert_eq!(read(f, CsvOptions::default()).table().rows(), 0);
        sniff(f, true);
    }
}

#[test]
fn missing_and_empty_differ() {
    let r = read(b"a,b\n,\"\"\n", CsvOptions::default());
    assert_eq!(back(&r.table()), rows(&[&["\0", ""]]));
}

#[test]
fn limits_hold() {
    // One wide row among many narrow ones stays small.
    let mut b = b"1\n".repeat(60_000);
    b.extend(vec![b','; 16_383]);
    b.push(b'\n');
    let r = read(
        &b,
        CsvOptions {
            header: false,
            ..CsvOptions::default()
        },
    );
    assert_eq!(r.table().cols.len(), 16_384);
    assert!(r.table().size() < 10 * b.len(), "{}", r.table().size());
    let mut r = Reader::new(CsvOptions::default()).unwrap();
    assert_eq!(r.feed(&vec![b','; 20_000], true), Err(Error::TooLarge));
    // A quote that never closes gives up after 16 MB, and keeps the text.
    let mut b = b"a,b\n\"x,1\n".to_vec();
    b.extend(b"y,2\n".repeat(5 << 20));
    let r = read(&b, CsvOptions::default());
    assert_eq!(r.table().rows(), 1 + (5 << 20));
    assert_eq!(r.notes().stray_quotes, 1);
    // Rows past the limit are left out, and it says so.
    let r = read(
        b"a\n1\n2\n3\n",
        CsvOptions {
            max_rows: 2,
            ..CsvOptions::default()
        },
    );
    assert_eq!((r.table().rows(), r.notes().cut), (2, true));
}

#[test]
fn a_two_megabyte_cell() {
    let long = "word ".repeat(400_000);
    let f = format!("a,b\n1,\"{long},\"\n2,x\n");
    let mut r = Reader::new(CsvOptions::default()).unwrap();
    for (i, p) in f.as_bytes().chunks(65_536).enumerate() {
        r.feed(p, (i + 1) * 65_536 >= f.len()).unwrap();
    }
    assert_eq!(r.table().cols[1].text.get(0).unwrap().len(), long.len() + 1);
    assert_eq!(again(&r, b',', true), f.as_bytes());
}

/// The rules of `csv/read.rs`, the plain way: one byte after another over
/// the whole file.
fn plain(b: &[u8], sep: u8) -> Vec<Vec<Option<Vec<u8>>>> {
    let end = |i: usize| match b.get(i) {
        None => Some(0),
        Some(b'\n') => Some(1),
        Some(b'\r') if b.get(i + 1) == Some(&b'\n') => Some(2),
        Some(b'\r') if i + 1 == b.len() => Some(1),
        _ => None,
    };
    let mut out: Vec<Vec<Option<Vec<u8>>>> = Vec::new();
    let mut row = Vec::new();
    let mut i = 0;
    while i < b.len() || !row.is_empty() {
        let mut cell = None;
        if b.get(i) == Some(&b'"') {
            let mut v = Vec::new();
            let mut j = i + 1;
            while j < b.len() {
                if b[j] != b'"' {
                    v.push(b[j]);
                    j += 1;
                } else if b.get(j + 1) == Some(&b'"') {
                    v.push(b'"');
                    j += 2;
                } else {
                    if end(j + 1).is_some() || b.get(j + 1) == Some(&sep) {
                        cell = Some(v);
                        i = j + 1;
                    }
                    break;
                }
            }
        }
        if cell.is_none() {
            let from = i;
            while end(i).is_none() && b[i] != sep {
                i += 1;
            }
            if i > from {
                cell = Some(b[from..i].to_vec());
            }
        }
        row.push(cell);
        if let Some(n) = end(i) {
            i += n;
            let r: Vec<_> = std::mem::take(&mut row);
            if r != [None] || out.first().is_some_and(|f| f.len() == 1) {
                out.push(r);
            }
        } else {
            i += 1;
        }
    }
    let w = out.iter().map(Vec::len).max().unwrap_or(0);
    out.iter_mut().for_each(|r| r.resize(w, None));
    out
}

fn soup(r: &mut Rng, n: usize) -> Vec<u8> {
    const BITS: [&[u8]; 14] = [
        b",",
        b",",
        b"\"",
        b"\"",
        b"\"\"",
        b"\n",
        b"\r\n",
        b"\r",
        b"a",
        b"12",
        b" ",
        "é".as_bytes(),
        "\u{1f34b}".as_bytes(),
        b"\xff",
    ];
    let mut b = Vec::new();
    for _ in 0..n {
        b.extend_from_slice(r.pick(&BITS));
    }
    b
}

#[test]
fn random_files_in_random_pieces() {
    let mut rng = Rng(1);
    let o = CsvOptions {
        header: false,
        ..CsvOptions::default()
    };
    for k in 0..30_000 {
        let len = rng.below(40) + 1;
        let b = soup(&mut rng, len);
        let whole = read(&b, o);
        let t = whole.table();
        assert_eq!(
            back(&t),
            plain(&b, b','),
            "{:?}",
            String::from_utf8_lossy(&b)
        );
        let bad = std::str::from_utf8(&b)
            .err()
            .map(|e| e.valid_up_to() as u64);
        // A BOM is looked for only at the start; none here.
        assert_eq!(whole.notes().bad_utf8, bad);
        let mut r = Reader::new(o).unwrap();
        let mut at = 0;
        while at < b.len() {
            let n = (rng.below(5) + usize::from(k % 2 == 0)).min(b.len() - at);
            r.feed(&b[at..at + n], false).unwrap();
            at += n;
        }
        r.feed(b"", true).unwrap();
        assert_eq!(
            back(&r.table()),
            back(&t),
            "{:?}",
            String::from_utf8_lossy(&b)
        );
        assert_eq!(format!("{:?}", r.notes()), format!("{:?}", whole.notes()));
        // Written and read again, the cells are the same.
        if t.rows() > 0 && !(t.cols.len() == 1 && back(&t)[0][0].is_none()) {
            let w = again(&r, b',', false);
            let t2 = read(&w, o).table();
            assert_eq!(
                back(&t2),
                back(&t),
                "{:?} -> {:?}",
                String::from_utf8_lossy(&b),
                String::from_utf8_lossy(&w)
            );
        }
    }
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = Rng(2);
    for _ in 0..20_000 {
        let n = rng.below(200);
        let b: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        let s = sniff(&b, rng.below(2) == 0);
        s.to_json();
        let r = read(
            &b,
            CsvOptions {
                separator: s.separator,
                cr: s.cr,
                skip: s.skip as u32,
                header: s.header,
                ..CsvOptions::default()
            },
        );
        let t = r.table();
        for c in &t.cols {
            for i in 0..t.rows() {
                c.text.get(i);
            }
        }
        // And whatever it was, a worksheet of it is well-formed text.
        let n = t.cols.len();
        let sheet = table::csv::SheetOut::new(&t, vec![b"x".to_vec(); n], vec![0; n], 2).unwrap();
        let xml = String::from_utf8(Writer::new(t, sheet).all()).unwrap();
        assert_eq!(xml.matches('<').count(), xml.matches('>').count());
        assert!(!xml.contains('\0'));
    }
}

#[test]
fn chunks_and_many_rows() {
    // Two chunks and a bit, with a column that starts in the last one.
    let mut f = String::from("id,city,note\n");
    for i in 0..150_000 {
        let city = ["Oslo", "Paris", ""][i % 3];
        let extra = if i == 140_000 { ",late" } else { "" };
        f.push_str(&format!("{i},{city},{}{extra}\n", i * 7919 % 100_003));
    }
    let r = read(f.as_bytes(), CsvOptions::default());
    let t = r.table();
    assert_eq!((t.rows(), t.cols.len()), (150_000, 4));
    assert_eq!(t.cols[3].text.get(140_000), Some(&b"late"[..]));
    assert_eq!(t.cols[3].text.get(139_999), None);
    assert_eq!(t.cols[1].text.get(149_998), Some(&b"Paris"[..]));
    assert_eq!(t.cols[1].text.get(149_999), None);
    assert_eq!(
        t.cols[2].text.get(70_000),
        Some((70_000u64 * 7919 % 100_003).to_string().as_bytes())
    );
}

#[test]
fn sniffing() {
    let s = |b: &str| {
        let s = sniff(b.as_bytes(), true);
        (s.separator, s.skip, s.header, s.columns)
    };
    assert_eq!(s("a,b\n1,2\n"), (b',', 0, true, 2));
    assert_eq!(s("sep=;\na;b\n1;2\n"), (b';', 1, true, 2));
    assert_eq!(
        s(
            "Account report\n\nFrom 2026-01-01\ndate;text;amount\n2026-01-02;Shop, big;-1,50\n2026-01-03;Rent;-9,00\n"
        ),
        (b';', 2, true, 3)
    );
    assert_eq!(s("1;2,5\n3;4,5\n"), (b';', 0, false, 2));
    assert_eq!(s("name\nAnna\nBo\n"), (b',', 0, false, 1));
    assert_eq!(s("amount\n12\n13\n"), (b',', 0, true, 1));
    assert_eq!(s("a\tb,c\n1\t2\n1\t2\n").0, b'\t');
}

#[test]
fn json_out() {
    use table::{Kind, ReadSpec};
    let t = table(&rows(&[
        &["1.50", "a\"b", "03/04/2026", "N/A"],
        &["", "\0", "x", "7"],
        &["1,234", "\u{1}\u{e9}", "31/12/2026", "8"],
    ]));
    let t = typed(&t, 0, ReadSpec::number(b'.', b','));
    let t = typed(
        &t,
        2,
        ReadSpec {
            order: table::date::Order::Dmy,
            ..ReadSpec::new(Kind::Date)
        },
    );
    let t = typed(
        &t,
        3,
        ReadSpec {
            blanks: vec![b"N/A".to_vec()],
            ..ReadSpec::new(Kind::Number)
        },
    );
    let keys: Vec<Vec<u8>> = ["n", "s", "d", "q"]
        .iter()
        .map(|s| s.as_bytes().to_vec())
        .collect();
    let out = Writer::new(t.clone(), JsonOut::new(&t, &keys, true).unwrap()).all();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "{\"n\":1.50,\"s\":\"a\\\"b\",\"d\":\"2026-04-03\",\"q\":\"N/A\"}\n\
         {\"n\":null,\"s\":null,\"d\":\"x\",\"q\":7}\n\
         {\"n\":1234,\"s\":\"\\u0001é\",\"d\":\"2026-12-31\",\"q\":8}\n"
    );
    let empty = Table::default();
    assert_eq!(
        Writer::new(empty.clone(), JsonOut::new(&empty, &[], false).unwrap()).all(),
        b"[]\n"
    );
}

#[test]
fn formulas_are_guarded() {
    use table::csv::formula_like;
    for (s, want) in [
        ("=1+1", true),
        ("@SUM(A1)", true),
        ("+cmd|' /C calc'!A0", true),
        ("-2+3+cmd|x", true),
        ("\t=1", true),
        ("-5", false),
        ("+46 70-123 45 67", false),
        ("-", false),
        ("---", false),
        ("(5)", false),
        ("a=b", false),
        ("- item", true),
        ("", false),
        ("-1,234.50", false),
    ] {
        assert_eq!(formula_like(s.as_bytes()), want, "{s:?}");
    }
    let t = table(&rows(&[&["=1+1", "-5"], &["=A1,B1", "@x"]]));
    let out = CsvOut {
        separator: b',',
        quote_all: false,
        bom: false,
        crlf: false,
        end_at_end: true,
        header: None,
        guard: true,
        guarded: 0,
    };
    let mut w = Writer::new(t, out);
    let mut b = Vec::new();
    assert!(w.next(&mut b));
    assert_eq!(b, b"'=1+1,-5\n\"'=A1,B1\",'@x\n");
    assert_eq!(w.format().guarded, 3);
}
