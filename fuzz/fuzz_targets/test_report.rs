//! Check that splitting a report across writes never changes the news. Small budgets reach both limits in a few lines.
#![no_main]

#[path = "../../crates/backend/src/test_report/reader.rs"]
mod reader;

use libfuzzer_sys::fuzz_target;
use protocol::TestNews;
use reader::Reader;
use std::collections::VecDeque;

fn read(bytes: &[u8], chunk: usize, line: usize, names: usize, messages: usize) -> Vec<TestNews> {
    let mut reader = Reader::new(VecDeque::<u8>::new(), line, names, messages);
    let mut news = Vec::new();
    for part in bytes.chunks(chunk) {
        let Some(input) = &mut reader.results else { break };
        input.extend(part);
        loop {
            let batch = reader.news();
            if batch.is_empty() {
                break;
            }
            assert!(batch.len() <= 500);
            news.extend(batch);
        }
    }
    news
}

fuzz_target!(|data: &[u8]| {
    let byte = |index| usize::from(data.get(index).copied().unwrap_or(0));
    let chunk = 1 + byte(0);
    let complete = data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let whole = read(&data[..complete], usize::MAX, 512, 1024, 256);
    assert_eq!(read(data, chunk, 512, 1024, 256), whole);

    // Each result costs 100 bytes plus the group, UTF-8 name, suite boundary and path, and separately two message bytes.
    let result = concat!(
        r#"{"Result":{"group":"g","name":"a > é","around":[1],"place":["src",1],"#,
        r#""outcome":"Passed","microseconds":1,"message":"ab"}}"#
    );
    let cost = 100 + 1 + 6 + 4 + 3;
    let names = cost * (1 + byte(1) % 4) + byte(2) % 3 - 1;
    let messages = byte(3) % 9;
    let limit = result.len() + byte(4) % 3;
    let report = format!("{result}\n").repeat(4) + "\"End\"\n";
    let news = read(report.as_bytes(), chunk, limit, names, messages);
    if limit <= result.len() {
        assert!(news.is_empty());
        return;
    }
    let count = (names / cost).min(4);
    assert_eq!(news.len(), count + 1);
    for (index, item) in news[..count].iter().enumerate() {
        let TestNews::Result(test) = item else { panic!("missing result") };
        if (index + 1) * 2 <= messages {
            assert_eq!(test.message, "ab");
        } else {
            assert!(test.message.starts_with("Too many tests have a message."));
        }
    }
    assert_eq!(news[count], if count == 4 { TestNews::End } else { TestNews::NoRoom });
    let broken = format!("{result}\n?\n\"End\"\n");
    assert!(matches!(read(broken.as_bytes(), chunk, limit, cost, 2).as_slice(), [TestNews::Result(_)]));
});
