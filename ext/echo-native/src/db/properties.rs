use super::{Connection, simple_char};

/// Exhaust the tokenizer used by our linked SQLite. Changes in its Unicode
/// tables must not silently invalidate the short-index/LIKE optimizations.
#[test]
fn folding_into_the_literal_query_alphabet_has_only_two_extra_cases() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE VIRTUAL TABLE g USING fts5(text,tokenize='trigram');
         CREATE VIRTUAL TABLE words USING fts5vocab(g,'instance');",
    )
    .unwrap();
    let mut words = db.prepare("SELECT offset, term FROM words").unwrap();
    let mut seen = 0;
    for start in (1..=0x10ffff).step_by(16384) {
        let input: Vec<_> = (start..start + 16384).filter_map(char::from_u32).collect();
        let text: String = input.iter().copied().chain([' ', ' ']).collect();
        db.execute("INSERT INTO g(rowid,text) VALUES(1,?1)", [text])
            .unwrap();
        let mut rows = words.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let c = input[row.get::<_, usize>(0).unwrap()];
            let folded = row
                .get_ref(1)
                .unwrap()
                .as_str()
                .unwrap()
                .chars()
                .next()
                .unwrap();
            if simple_char(c) || simple_char(folded) {
                let expected = match c {
                    'K' => 'k',
                    'ſ' => 's',
                    other => other.to_ascii_lowercase(),
                };
                assert_eq!(folded, expected, "U+{:04X}", c as u32);
            }
            seen += 1;
        }
        db.execute("DELETE FROM g", []).unwrap();
    }
    assert_eq!(seen, 0x110000 - 0x800 - 1); // All scalars except NUL.
}
