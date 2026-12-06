//! Общие данные для тестов модуля.

use crate::plugins::listen_time::ListenStats;

use super::file::{DeviceInfo, DeviceStats};

pub const ID: &str = "47f67e53787b47a7a1b8c5a51257f724";
pub const OTHER_ID: &str = "0f3c00000000000000000000000000e1";

pub fn device(id: &str, name: &str, days: &[((i32, u32, u32), u64)]) -> DeviceStats {
    let mut stats = ListenStats::default();
    for &(day, secs) in days {
        stats.add(day, secs);
    }
    DeviceStats {
        info: DeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            platform: "linux".to_owned(),
        },
        updated: 1_764_870_316,
        stats,
    }
}

pub fn sample() -> DeviceStats {
    let mut device = device(
        ID,
        "Рабочий ПК",
        &[((2026, 12, 3), 28_758), ((2026, 12, 4), 7_950)],
    );
    device.info.platform = "windows".to_owned();
    device.stats.streak.count = 13;
    device.stats.streak.best = 20;
    device.stats.streak.last = Some((2026, 12, 4));
    device
}
