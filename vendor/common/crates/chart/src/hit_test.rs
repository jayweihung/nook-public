//! 游標命中哪個數列：src/model/internal-hit-test.ts、renderers/hit-test-common.ts、range-hit-test.ts、
//! line-hit-test.ts（LineType.Simple、沒有點標記）、horizontal-line-renderer 的 hitTest。

/// HitTestPriority
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Range,
    Line,
    Point,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub distance: f64,
    pub priority: Priority,
}

/// isBetterHit：點優先，同等級比距離，一樣近不換
pub fn is_better_hit(c: &Candidate, best: Option<&Candidate>) -> bool {
    let Some(b) = best else { return true };
    if c.priority == Priority::Point && b.priority != Priority::Point {
        return true;
    }
    if b.priority == Priority::Point && c.priority != Priority::Point {
        return false;
    }
    c.distance < b.distance
}

pub fn distance_to_segment(x: f64, y: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    if dx == 0.0 && dy == 0.0 {
        return (x - x1).hypot(y - y1);
    }
    let p = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - (x1 + dx * p)).hypot(y - (y1 + dy * p))
}

/// 範圍型（K 棒的高低、量柱的頂到底）。items：(時間點索引, x, 範圍一端, 另一端)，已按 x 排好、只含可見範圍。
pub fn series_range(
    items: &[(i64, f64, f64, f64)],
    x: f64,
    y: f64,
    bar_spacing: f64,
    tolerance: f64,
) -> Option<Candidate> {
    if items.is_empty() {
        return None;
    }
    let radius = bar_spacing / 2.0 + tolerance;
    let from = items.partition_point(|it| it.1 < x - radius);
    let to = from + items[from..].partition_point(|it| it.1 <= x + radius);
    let mut min = f64::INFINITY;
    for i in from..to {
        let (t, ix, a, b) = items[i];
        let start = match i.checked_sub(1).map(|p| items[p]) {
            Some(prev) if prev.0 == t - 1 => (prev.1 + ix) / 2.0,
            _ => ix - bar_spacing / 2.0,
        };
        let end = match items.get(i + 1) {
            Some(next) if next.0 == t + 1 => (ix + next.1) / 2.0,
            _ => ix + bar_spacing / 2.0,
        };
        if x < start - tolerance || x > end + tolerance {
            continue;
        }
        let (top, bottom) = (a.min(b), a.max(b));
        if y >= top && y <= bottom {
            min = min.min(0.0);
            continue;
        }
        if y >= top - tolerance && y <= bottom + tolerance {
            min = min.min((y - top).abs().min((bottom - y).abs()));
        }
    }
    min.is_finite().then_some(Candidate {
        distance: min,
        priority: Priority::Range,
    })
}

/// 線（LineType.Simple、沒有點標記）。points：可見範圍（含左右各多一點）的 (x, y)。
pub fn line_series(
    points: &[(f64, f64)],
    x: f64,
    y: f64,
    line_width: f64,
    point_markers_radius: Option<f64>,
    bar_spacing: f64,
    tolerance: f64,
) -> Option<Candidate> {
    if points.is_empty() {
        return None;
    }
    let radius = (line_width / 2.0).max(point_markers_radius.unwrap_or(0.0)) + tolerance;
    // 點的圓（pointMarkersVisible）命中優先於線
    let mut point_min = f64::INFINITY;
    if let Some(pr) = point_markers_radius {
        let r = pr + tolerance;
        for &(px, py) in points.iter().filter(|p| (p.0 - x).abs() <= r) {
            let d = (x - px).hypot(y - py);
            if d <= r {
                point_min = point_min.min(d);
            }
        }
    }
    let point = |d: f64| {
        d.is_finite().then_some(Candidate {
            distance: d,
            priority: Priority::Point,
        })
    };
    if points.len() < 2 {
        let (px, py) = points[0];
        let half = (bar_spacing / 2.0).max(radius);
        let d = distance_to_segment(x, y, px - half, py, px + half, py);
        return point(if d <= radius {
            point_min.min(d)
        } else {
            point_min
        });
    }
    let cand_from = points.partition_point(|p| p.0 < x - radius);
    let cand_to = cand_from + points[cand_from..].partition_point(|p| p.0 <= x + radius);
    let mut min = f64::INFINITY;
    for i in cand_from.max(1)..(cand_to + 1).min(points.len()) {
        let ((x1, y1), (x2, y2)) = (points[i - 1], points[i]);
        if !(x >= x1 - radius && x <= x2 + radius) {
            continue;
        }
        let d = distance_to_segment(x, y, x1, y1, x2, y2);
        if d <= radius {
            min = min.min(d);
        }
    }
    if point_min.is_finite() {
        return point(point_min);
    }
    min.is_finite().then_some(Candidate {
        distance: min,
        priority: Priority::Line,
    })
}

/// 水平線（最新價線）：上下 線寬 + 7 以內算命中
pub fn horizontal_line(item_y: f64, y: f64, line_width: f64) -> Option<Candidate> {
    (y >= item_y - line_width - 7.0 && y <= item_y + line_width + 7.0).then_some(Candidate {
        distance: (y - item_y).abs(),
        priority: Priority::Point,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 線寬 2、容差 3：線的命中半徑 4；開了點（半徑 3）變 6，而且點優先
    #[test]
    fn point_markers_widen_and_win() {
        let pts = [(0.0, 0.0), (10.0, 0.0)];
        assert_eq!(line_series(&pts, 0.0, 5.0, 2.0, None, 6.0, 3.0), None);
        assert_eq!(
            line_series(&pts, 0.0, 5.0, 2.0, Some(3.0), 6.0, 3.0),
            Some(Candidate {
                distance: 5.0,
                priority: Priority::Point
            })
        );
        // 離兩端的點都超過 6、在線上：還是線；線的命中半徑也跟著變 6（沒開點是 4）
        let long = [(0.0, 0.0), (20.0, 0.0)];
        assert_eq!(line_series(&long, 10.0, 5.0, 2.0, None, 6.0, 3.0), None);
        assert_eq!(
            line_series(&long, 10.0, 5.0, 2.0, Some(3.0), 6.0, 3.0),
            Some(Candidate {
                distance: 5.0,
                priority: Priority::Line
            })
        );
        assert_eq!(
            line_series(&long, 10.0, 1.0, 2.0, Some(3.0), 6.0, 3.0),
            Some(Candidate {
                distance: 1.0,
                priority: Priority::Line
            })
        );
    }
}
