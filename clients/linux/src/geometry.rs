//! Hyprland capture geometry. Use an upright frame and the compositor's
//! post-transform logical dimensions. Raw, rotated buffers must be oriented
//! before encoding. Applying the output scale again would move the pointer.

use freefall_client_core::plan::Mapping;
use freefall_client_core::privacy::WindowInfo;
use freefall_client_core::protocol::DisplayInfo;

/// Snapshot for one output or one complete, uncropped window on that output.
/// A window's stableId distinguishes two windows owned by the same process.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub display: DisplayInfo,
    /// Wayland output transform. Even a 180° rotation invalidates a pending point.
    pub transform: u32,
    pub window: Option<(String, WindowInfo)>,
}

fn contains([x, y, w, h]: [f64; 4], (px, py): (f64, f64)) -> bool {
    let (right, bottom) = (x + w, y + h);
    right.is_finite() && bottom.is_finite() && x <= px && px < right && y <= py && py < bottom
}

impl Geometry {
    /// Recheck against a fresh snapshot from the same compositor session.
    /// Missing output/window or a changed target requires a new observation.
    /// This checks geometry only. The caller still needs to check focus and
    /// occlusion before acting.
    pub fn to_global(&self, current: Option<&Self>, frame: [u32; 2], [px, py]: [i64; 2]) -> Result<(f64, f64), String> {
        if current != Some(self) {
            return Err("capture target or geometry changed".into());
        }
        let display = &self.display;
        if self.transform > 7 || !display.scale.is_finite() || display.scale <= 0.0 {
            return Err("invalid output transform or scale".into());
        }
        let [x, y] = display.origin;
        let bounds = [x, y, display.width_pt, display.height_pt];
        let region = match &self.window {
            Some((id, window)) if !id.trim().is_empty() && window.on_screen && window.owner.pid != 0 => window.rect,
            Some(_) => return Err("invalid or hidden window".into()),
            None => bounds,
        };
        let point = Mapping { region, frame }.to_global(px, py)?;
        if !contains(bounds, point) || !contains(region, point) {
            return Err("point outside the captured output or window".into());
        }
        Ok(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::privacy::TargetBinding;

    fn left() -> Geometry {
        // 2560x1600 at 4/3 scale, to the left of the primary display.
        Geometry {
            display: DisplayInfo {
                id: 1,
                origin: [-1920.0, 240.0],
                width_pt: 1920.0,
                height_pt: 1200.0,
                scale: 4.0 / 3.0,
            },
            transform: 0,
            window: None,
        }
    }

    #[test]
    fn downscaled_frames_map_to_pixel_centres_on_each_output() {
        let a = left();
        assert_eq!(a.to_global(Some(&a), [1280, 800], [0, 0]).unwrap(), (-1919.25, 240.75));
        assert_eq!(
            a.to_global(Some(&a), [1280, 800], [1279, 799]).unwrap(),
            (-0.75, 1439.25)
        );
        let b = Geometry {
            display: DisplayInfo {
                id: 2,
                origin: [0.0, -100.0],
                width_pt: 1440.0,
                height_pt: 2560.0,
                scale: 1.5,
            },
            transform: 1, // 3840x2160 in portrait orientation
            window: None,
        };
        assert_eq!(b.to_global(Some(&b), [720, 1280], [719, 0]).unwrap(), (1439.0, -99.0));
        assert!(a.to_global(Some(&b), [1280, 800], [0, 0]).is_err());
    }

    #[test]
    fn whole_window_maps_each_axis_and_refuses_pixels_on_another_output() {
        let mut a = left();
        a.window = Some((
            "18000000".into(),
            WindowInfo {
                owner: TargetBinding {
                    pid: 51,
                    start_time: 80,
                },
                rect: [-300.0, 440.0, 400.0, 300.0],
                on_screen: true,
            },
        ));
        let map = |now| a.to_global(now, [200, 150], [0, 0]);
        assert_eq!(map(Some(&a)).unwrap(), (-299.0, 441.0));
        // Odd encoded height after downscaling. The middle row is still
        // centred on the window, independent of the horizontal scale.
        let (x, y) = a.to_global(Some(&a), [199, 149], [99, 74]).unwrap();
        assert!((x + 100.0).abs() < 1e-9 && (y - 590.0).abs() < 1e-9);
        assert!(a.to_global(Some(&a), [200, 150], [150, 0]).is_err());
        assert!(map(None).is_err());
        let mut now = a.clone();
        now.window.as_mut().unwrap().0 = "18000001".into();
        assert!(map(Some(&now)).is_err());
        let mut reused = a.clone();
        reused.window.as_mut().unwrap().1.owner.start_time += 1;
        assert!(map(Some(&reused)).is_err());
        let mut moved = a.clone();
        moved.window.as_mut().unwrap().1.rect[0] -= 1.0;
        assert!(map(Some(&moved)).is_err());
    }

    #[test]
    fn refuses_stale_transform_bad_metadata_and_invalid_pixels() {
        let a = left();
        let mut now = a.clone();
        now.transform = 2;
        assert!(a.to_global(Some(&now), [1280, 800], [20, 20]).is_err());
        for p in [[-1, 0], [1280, 0], [0, 800]] {
            assert!(a.to_global(Some(&a), [1280, 800], p).is_err());
        }
        assert!(a.to_global(Some(&a), [0, 800], [0, 0]).is_err());
        for w in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            let mut bad = a.clone();
            bad.display.width_pt = w;
            assert!(bad.to_global(Some(&bad), [1280, 800], [0, 0]).is_err());
        }
    }
}
