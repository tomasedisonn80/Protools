use soundcraft_model::{Clip, Fade};
use soundcraft_time::Samples;

/// Keep the occupied portion of each intersected fade on both clips. A native edge fade always
/// reaches silence at its outer edge, so a sliced curve with a nonzero edge needs gain points.
pub(super) fn preserve(original: &Clip, left: &mut Clip, right: &mut Clip) {
    if !original.is_audio() {
        return;
    }
    let cut = left.length;
    let mut fade_in = Fade::default();
    let mut fade_out = Fade::default();
    if original.fade_in.len > cut {
        fade_in = original.fade_in;
        left.fade_in = Fade::default();
    }
    if original.length - original.fade_out.len < cut {
        fade_out = original.fade_out;
        right.fade_out = Fade::default();
    }
    if fade_in.len == 0 && fade_out.len == 0 {
        return;
    }
    let curve = Curve { original, fade_in, fade_out };
    left.gain_env = curve.slice(0, cut);
    right.gain_env = curve.slice(cut, original.length);
}

type Point = (Samples, f32);

struct Curve<'a> {
    original: &'a Clip,
    fade_in: Fade,
    fade_out: Fade,
}

impl Curve<'_> {
    fn point(&self, at: Samples) -> Point {
        if at >= self.fade_in.len && at <= self.original.length - self.fade_out.len {
            return (at, self.original.env_db_at(at) + self.original.gain_db);
        }
        let gain = self.original.gain_at_with_fades(at, self.fade_in, self.fade_out);
        (at, if gain > 0.0 { soundcraft_dsp::gain_to_db(gain) } else { soundcraft_dsp::MIN_DB })
    }

    fn slice(&self, start: Samples, end: Samples) -> Vec<Point> {
        let mut knots = vec![start, end];
        knots.extend(self.original.gain_env.iter().map(|&(time, _)| time).filter(|time| start < *time && *time < end));
        let edges = [(0, self.fade_in.len), (self.original.length - self.fade_out.len, self.original.length)];
        for (first, last) in edges {
            // Seed each curve to detect curvature on either side of its inflection, then refine
            // in gain space to the precision useful for PCM.
            knots.extend((0..=32).map(|i| first + (last - first) * i / 32).filter(|time| start < *time && *time < end));
        }
        knots.sort_unstable();
        knots.dedup();
        let mut left = self.point(start);
        let mut points = vec![left];
        for time in knots.into_iter().skip(1) {
            let right = self.point(time);
            self.subdivide(left, right, &mut points, 12);
            left = right;
        }
        for (time, db) in &mut points {
            *time -= start;
            *db -= self.original.gain_db;
        }
        points
    }

    fn subdivide(&self, left: Point, right: Point, points: &mut Vec<Point>, remaining: usize) {
        let span = right.0 - left.0;
        if span > 1 && remaining > 0 {
            let middle = self.point(left.0 + span / 2);
            let fraction = (middle.0 - left.0) as f32 / span as f32;
            // Clip gain caps the absolute level at +48 dB before the original fade.
            let linear = |db: f32| soundcraft_dsp::db_to_gain(db.min(48.0));
            let expected = linear(middle.1);
            let interpolated = linear(left.1 + (right.1 - left.1) * fraction);
            if (expected - interpolated).abs() > 1e-5 * expected.max(1.0) {
                self.subdivide(left, middle, points, remaining - 1);
                self.subdivide(middle, right, points, remaining - 1);
                return;
            }
        }
        points.push(right);
    }
}
