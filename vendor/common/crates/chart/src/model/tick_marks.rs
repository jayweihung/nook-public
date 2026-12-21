//! src/model/tick-marks.ts（不含 ignoreWhitespaceIndices：checkIndicesForData 固定 false）

use super::horz_scale_time::{HorzTime, TimeScalePoint};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickMark {
    pub index: i64,
    pub time: HorzTime,
    pub weight: u32,
}

#[derive(Clone, Debug, Default)]
pub struct TickMarks {
    marks_by_weight: BTreeMap<u32, Vec<TickMark>>,
    uniform_distribution: bool,
}

impl TickMarks {
    pub fn set_uniform_distribution(&mut self, v: bool) {
        self.uniform_distribution = v;
    }

    pub fn set_time_scale_points(&mut self, points: &[TimeScalePoint], first_changed: usize) {
        self.remove_marks_since_index(first_changed);
        for (index, p) in points.iter().enumerate().skip(first_changed) {
            self.marks_by_weight
                .entry(p.weight)
                .or_default()
                .push(TickMark {
                    index: index as i64,
                    time: p.time,
                    weight: p.weight,
                });
        }
    }

    fn remove_marks_since_index(&mut self, since: usize) {
        if since == 0 {
            self.marks_by_weight.clear();
            return;
        }
        let since = since as i64;
        self.marks_by_weight.retain(|_, marks| {
            if since <= marks[0].index {
                return false;
            }
            let keep = marks.partition_point(|m| m.index < since);
            marks.truncate(keep);
            true
        });
    }

    pub fn build(&self, spacing: f64, max_width: f64) -> Vec<TickMark> {
        let max_indexes_per_mark = (max_width / spacing).ceil();
        let mut marks: Vec<TickMark> = Vec::new();
        for current in self.marks_by_weight.values().rev() {
            let prev = std::mem::take(&mut marks);
            let mut ptr = 0;
            let mut right = f64::INFINITY;
            let mut left = f64::NEG_INFINITY;
            for mark in current {
                let cur = mark.index as f64;
                while ptr < prev.len() {
                    let last = prev[ptr].index as f64;
                    if last < cur {
                        marks.push(prev[ptr]);
                        ptr += 1;
                        left = last;
                        right = f64::INFINITY;
                    } else {
                        right = last;
                        break;
                    }
                }
                if right - cur >= max_indexes_per_mark && cur - left >= max_indexes_per_mark {
                    marks.push(*mark);
                    left = cur;
                } else if self.uniform_distribution {
                    return prev;
                }
            }
            marks.extend_from_slice(&prev[ptr..]);
        }
        marks
    }
}
