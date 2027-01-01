use std::fs;
use std::thread;
use std::time::Duration;

use crate::bench::Bench;

const LARGEST_MEMORY: u64 = 48 * 1024;
const OBSERVED: Duration = Duration::from_secs(2);
const MOST_IDLE_TICKS: u64 = 1;
const CONNECTIONS: usize = 400;
const MOST_GROWTH: u64 = 4 * 1024;

fn ticks(process: u32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).unwrap();
    let (_, fields) = stat.rsplit_once(')').unwrap();
    let fields: Vec<_> = fields.split_whitespace().collect();
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

fn kilobytes(process: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{process}/status")).unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("RssAnon:"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn an_idle_service_uses_no_processor_time_and_little_memory() {
    let bench = Bench::start();
    for number in 0..100_u8 {
        bench.photo(&format!("{number}.jpg"), number);
    }
    let mut view = bench.view();
    bench.add_library(&view);
    view.wait_for_thumbnails(100);

    let before = ticks(bench.process());
    thread::sleep(OBSERVED);
    let used = ticks(bench.process()) - before;
    let memory = kilobytes(bench.process());

    assert!(used <= MOST_IDLE_TICKS, "{used} ticks while idle");
    assert!(memory <= LARGEST_MEMORY, "{memory} kB of memory");
}

#[test]
fn closed_connections_leave_nothing_behind() {
    let bench = Bench::start();
    let memory_after_connections = || {
        for _ in 0..CONNECTIONS {
            drop(bench.view());
        }
        thread::sleep(OBSERVED);
        kilobytes(bench.process())
    };
    let warmed_up = memory_after_connections();
    let growth = memory_after_connections().saturating_sub(warmed_up);

    assert!(growth <= MOST_GROWTH, "{growth} kB more memory");
}
