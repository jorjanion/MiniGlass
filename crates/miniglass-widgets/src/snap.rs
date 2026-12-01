pub fn snap_value(v: i32, grid_size: i32, snap_enabled: bool) -> i32 {
    if !snap_enabled || grid_size <= 1 {
        return v;
    }
    let rem = v.rem_euclid(grid_size);
    if rem * 2 >= grid_size {
        v + (grid_size - rem)
    } else {
        v - rem
    }
}

pub fn snap_rect(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    grid_size: i32,
    snap_enabled: bool,
    siblings: &[(i32, i32, i32, i32)],
) -> (i32, i32, i32, i32) {
    let mut sx = x;
    let mut sy = y;
    let mut aligned_x = false;
    let mut aligned_y = false;

    if snap_enabled {
        let magnet = (grid_size / 2).max(8);
        for &(ox, oy, ow, oh) in siblings {
            if !aligned_x {
                if (x - ox).abs() <= magnet {
                    sx = ox;
                    aligned_x = true;
                } else if (x - (ox + ow + grid_size)).abs() <= magnet {
                    sx = ox + ow + grid_size;
                    aligned_x = true;
                }
            }
            if !aligned_y {
                if (y - oy).abs() <= magnet {
                    sy = oy;
                    aligned_y = true;
                } else if (y - (oy + oh + grid_size)).abs() <= magnet {
                    sy = oy + oh + grid_size;
                    aligned_y = true;
                }
            }
        }
    }

    if !aligned_x {
        sx = snap_value(x, grid_size, snap_enabled);
    }
    if !aligned_y {
        sy = snap_value(y, grid_size, snap_enabled);
    }
    let sw = snap_value(w.max(180), grid_size, snap_enabled).max(180);
    let sh = snap_value(h.max(120), grid_size, snap_enabled).max(120);

    (sx, sy, sw, sh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_snap_rounds_nearest_and_respects_toggle() {
        assert_eq!(snap_value(23, 16, true), 16);
        assert_eq!(snap_value(25, 16, true), 32);
        assert_eq!(snap_value(23, 16, false), 23);
    }

    #[test]
    fn smart_align_snaps_to_sibling_edges() {
        let siblings = [(100, 50, 300, 140)];
        let (x, y, _, _) = snap_rect(104, 52, 240, 140, 16, true, &siblings);
        assert_eq!(x, 100);
        assert_eq!(y, 50);
    }
}
