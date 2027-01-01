//! Map a hand movement between unit-square windows in a logical monitor grid.
/// Select a numbered window from equal-width bands of the mirrored camera preview.
pub fn monitor_at(window_count: usize, x: f32) -> Option<usize> {
    if window_count == 0 || !(0.0..=1.0).contains(&x) {
        return None;
    }
    Some(((x * window_count as f32) as usize).min(window_count - 1))
}

pub fn advance(
    cells: &[[i32; 2]],
    window: usize,
    start: [f32; 2],
    delta: [f32; 2],
) -> (usize, [f32; 2]) {
    let mut end = [start[0] + delta[0], start[1] + delta[1]];
    let mut first = None;
    for axis in 0..2 {
        let direction = if end[axis] >= 1.0 && delta[axis] > 0.0 {
            1
        } else if end[axis] <= 0.0 && delta[axis] < 0.0 {
            -1
        } else {
            continue;
        };
        let edge = if direction > 0 { 1.0 } else { 0.0 };
        let time = (edge - start[axis]) / delta[axis];
        if first.is_none_or(|(best, _, _)| time < best) {
            first = Some((time, axis, direction));
        }
    }
    if let (Some(cell), Some((time, axis, direction))) = (cells.get(window), first) {
        let mut neighbor = *cell;
        neighbor[axis] += direction;
        if let Some(next) = cells.iter().position(|c| *c == neighbor) {
            let along = 1 - axis;
            end[along] = start[along] + time * delta[along];
            // An inset absorbs tracking jitter when entering from the other side.
            end[axis] = if direction > 0 { 0.015 } else { 0.985 };
            return (next, end.map(|v| v.clamp(0.0, 1.0)));
        }
    }
    (window, end.map(|v| v.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_selection_uses_numbered_horizontal_thirds() {
        for (x, index) in [
            (0.0, 0), (0.333, 0), (1.0 / 3.0, 1), (0.5, 1),
            (0.666, 1), (2.0 / 3.0, 2), (0.9, 2), (1.0, 2),
        ] {
            assert_eq!(monitor_at(3, x), Some(index));
        }
        assert_eq!(monitor_at(0, 0.5), None);
        assert_eq!(monitor_at(2, 0.5), Some(1));
        assert_eq!(monitor_at(3, -0.1), None);
        assert_eq!(monitor_at(3, 1.1), None);
    }
    #[test]
    fn crossing_and_return_use_the_fraction_at_the_edge() {
        let grid = [[0, 0], [1, 0], [1, -1]];
        let (next, at) = advance(&grid, 0, [0.9, 0.05], [0.2, 0.1]);
        assert_eq!(next, 1);
        assert!((at[1] - 0.1).abs() < 0.00001);
        assert_eq!(advance(&grid, 1, at, [-0.05, 0.0]).0, 0);
        assert_eq!(
            advance(&grid, 1, [0.25, 0.01], [0.0, -0.1]),
            (2, [0.25, 0.985])
        );
        assert_eq!(
            advance(&grid, 2, [0.25, 0.99], [0.0, 0.1]),
            (1, [0.25, 0.015])
        );
        assert_eq!(advance(&grid, 0, [0.5, 0.99], [0.0, 0.1]), (0, [0.5, 1.0]));
    }
}
