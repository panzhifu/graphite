use super::{EmployeeView, Spot};
use gpui_kit::{App, Context, RenderImage, Task};
use image::{Frame, RgbaImage};
use pg_employee::Model;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

const MAX_JOBS: usize = 3;
const CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 1_536;
const TURN: u16 = 180;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    index: usize,
    angle: u16,
    side: u32,
}

impl Key {
    fn new(spot: Spot, yaw: f32, dpr: f32) -> Self {
        let angle = (yaw.to_degrees() * 0.5).round() as i32;
        let side = ((spot.side * dpr * 1.25).ceil().clamp(192., MAX_SIDE as f32) as u32)
            .next_multiple_of(64)
            .min(MAX_SIDE);
        Self {
            index: spot.index,
            angle: angle.rem_euclid(i32::from(TURN)) as u16,
            side,
        }
    }

    fn distance(self, other: Self) -> (u16, u32) {
        let diff = self.angle.abs_diff(other.angle);
        (diff.min(TURN - diff), self.side.abs_diff(other.side))
    }

    fn bytes(self) -> usize {
        self.side as usize * self.side as usize * 4
    }
}

pub(super) struct Portrait {
    key: Key,
    pub image: Arc<RenderImage>,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Portrait {
    fn render(key: Key, model: &Model) -> Result<Self, String> {
        let rgba = model.render(key.side, (f32::from(key.angle) * 2.).to_radians())?;
        Self::from_pixels(key, rgba)
    }

    fn from_pixels(key: Key, mut pixels: Vec<u8>) -> Result<Self, String> {
        if pixels.len() != key.bytes() {
            return Err("形象图像尺寸不正确".into());
        }
        let side = key.side as usize;
        let (mut left, mut right, mut top, mut bottom) = (side, 0, side, 0);
        for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel.swap(0, 2);
            if pixel[3] >= 24 {
                left = left.min(i % side);
                right = right.max(i % side + 1);
                top = top.min(i / side);
                bottom = bottom.max(i / side + 1);
            }
        }
        if bottom == 0 {
            return Err("形象没有可见像素".into());
        }
        let buffer = RgbaImage::from_raw(key.side, key.side, pixels).ok_or("形象图像无效")?;
        let offset = |n: usize| n as f32 / side as f32 - 0.5;
        Ok(Self {
            key,
            image: Arc::new(RenderImage::new(vec![Frame::new(buffer)])),
            left: offset(left),
            right: offset(right),
            top: offset(top),
            bottom: offset(bottom),
        })
    }

    pub fn hit(&self, spot: Spot, x: f32, y: f32) -> bool {
        let u = (x - spot.x) / spot.side + 0.5;
        let v = (y - spot.y) / spot.side + 0.5;
        if !(0.0..1.).contains(&u) || !(0.0..1.).contains(&v) {
            return false;
        }
        let side = self.key.side as f32;
        let i = (v * side) as usize * self.key.side as usize + (u * side) as usize;
        self.image
            .as_bytes(0)
            .and_then(|p| p.get(4 * i + 3))
            .is_some_and(|&alpha| alpha >= 24)
    }
}

pub(super) fn contact_shadow() -> Arc<RenderImage> {
    let image = RgbaImage::from_fn(192, 48, |x, y| {
        let r2 = ((x as f32 - 95.5) / 96.).powi(2) + ((y as f32 - 23.5) / 24.).powi(2);
        let alpha = 52. * (1. - r2).max(0.).powi(3);
        image::Rgba([23, 15, 8, alpha as u8])
    });
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

#[derive(Default)]
pub(super) struct Cache {
    frames: VecDeque<Portrait>,
    jobs: HashMap<usize, Task<()>>,
    wanted: Vec<Key>,
    pub errors: HashMap<usize, String>,
}

impl Cache {
    // Draw and hit-test the same texture. A late result cannot displace a better match.
    pub fn get(&self, index: usize) -> Option<&Portrait> {
        let key = self.wanted.iter().find(|k| k.index == index)?;
        self.frames
            .iter()
            .filter(|p| p.key.index == index)
            .min_by_key(|p| p.key.distance(*key))
    }

    fn insert(&mut self, portrait: Portrait, mut discard: impl FnMut(Arc<RenderImage>)) {
        self.frames.push_front(portrait);
        let mut bytes: usize = self.frames.iter().map(|p| p.key.bytes()).sum();
        // Keep a current texture for every visible employee, plus bounded history.
        while bytes > CACHE_BYTES || self.frames.len() > self.wanted.len().max(32) {
            let Some(i) = self
                .frames
                .iter()
                .rposition(|p| self.get(p.key.index).is_none_or(|best| best.key != p.key))
            else {
                break;
            };
            if let Some(old) = self.frames.remove(i) {
                bytes -= old.key.bytes();
                discard(old.image);
            }
        }
    }

    pub fn clear(&mut self, cx: &mut App) {
        for old in self.frames.drain(..) {
            cx.drop_image(old.image, None);
        }
        *self = Self::default();
    }

    /// Drop cached frames for one employee after its avatar or index changed.
    pub fn invalidate(&mut self, index: usize, cx: &mut App) {
        let mut kept = VecDeque::with_capacity(self.frames.len());
        for frame in self.frames.drain(..) {
            if frame.key.index == index {
                cx.drop_image(frame.image, None);
            } else {
                kept.push_back(frame);
            }
        }
        self.frames = kept;
        self.jobs.remove(&index);
        self.errors.remove(&index);
    }
}

impl EmployeeView {
    pub(super) fn prepare(&mut self, spots: &[Spot], dpr: f32, cx: &mut Context<Self>) {
        self.cache.wanted.clear();
        let max_side = (CACHE_BYTES / 4 / spots.len().max(1)).isqrt().max(1) as u32;
        for &spot in spots {
            let index = spot.index;
            let Some(model) = self.employees[index].model.as_ref() else {
                continue;
            };
            let mut key = Key::new(spot, self.scene.yaw(index), dpr);
            key.side = key.side.min(max_side);
            self.cache.wanted.push(key);
            if self.cache.errors.contains_key(&index)
                || self.cache.jobs.contains_key(&index)
                || self.cache.jobs.len() >= MAX_JOBS
            {
                continue;
            }
            if let Some(current) = self.cache.get(index)
                && (self.scene.moving() || current.key == key)
            {
                continue;
            }

            let model = model.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { Portrait::render(key, &model) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.cache.jobs.remove(&index);
                    match result {
                        Ok(frame) => view.cache.insert(frame, |image| cx.drop_image(image, None)),
                        Err(reason) if view.cache.wanted.contains(&key) => {
                            view.cache.errors.insert(index, reason);
                        }
                        Err(_) => {}
                    }
                    cx.notify();
                });
            });
            self.cache.jobs.insert(index, task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(angle: u16) -> Portrait {
        let key = Key {
            index: 0,
            angle,
            side: 2,
        };
        Portrait::from_pixels(
            key,
            vec![200, 70, 40, 255, 0, 0, 0, 0, 120, 0, 0, 23, 24, 0, 0, 24],
        )
        .unwrap()
    }

    #[test]
    fn rotation_keeps_full_display_resolution() {
        let spot = Spot {
            index: 0,
            x: 0.,
            y: 0.,
            side: 600.,
        };
        let key = Key::new(spot, 0.5, 2.0);
        assert_eq!(key.side, MAX_SIDE);
    }

    #[test]
    fn alpha_hit_uses_exact_uploaded_bgra_frame() {
        let portrait = sample(0);
        let spot = Spot {
            index: 0,
            x: 60.,
            y: 100.,
            side: 40.,
        };
        assert_eq!(
            &portrait.image.as_bytes(0).unwrap()[..4],
            &[40, 70, 200, 255]
        );
        assert!(portrait.hit(spot, 41., 81.));
        assert!(!portrait.hit(spot, 61., 81.));
        assert!(!portrait.hit(spot, 41., 101.));
        assert!(portrait.hit(spot, 61., 101.));
        assert!(!portrait.hit(spot, 80., 101.));
    }

    #[test]
    fn eviction_keeps_the_visible_texture_and_releases_old_images() {
        let mut cache = Cache::default();
        cache.wanted.push(sample(0).key);
        let mut removed = Vec::new();
        for angle in 0..48 {
            cache.insert(sample(angle), |image| removed.push(image.id));
        }
        assert_eq!(cache.frames.len(), 32);
        assert_eq!(removed.len(), 16);
        assert_eq!(cache.get(0).unwrap().key.angle, 0);
    }

    #[test]
    fn late_frames_never_replace_a_closer_angle_across_zero() {
        let mut cache = Cache::default();
        cache.wanted.push(sample(1).key);
        cache.frames.push_front(sample(179));
        cache.frames.push_front(sample(8));
        assert_eq!(cache.get(0).unwrap().key.angle, 179);
        cache.frames.push_front(sample(1));
        cache.frames.push_front(sample(0));
        assert_eq!(cache.get(0).unwrap().key.angle, 1);
    }
}
