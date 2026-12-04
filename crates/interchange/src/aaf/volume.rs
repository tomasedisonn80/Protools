//! Whole-track, linear Amplitude automation on a same-length sound sequence.
use super::*;

const CLASS_VARYING_VALUE: &str = "0d010101-0101-3e00-060e-2b3402060101";
const CLASS_CONTROL_POINT: &str = "0d010101-0101-1900-060e-2b3402060101";
const PID_INTERPOLATION_DEFINITIONS: u16 = 0x2609;
const PID_POINT_TIME: u16 = 0x1A03;
const PID_POINT_VALUE: u16 = 0x1A02;
const PID_INTERPOLATION: u16 = 0x4E01;
const PID_POINT_LIST: u16 = 0x4E02;
const LINEAR: [u8; 16] = [0xA4, 0x85, 0x6C, 0x5B, 0xDE, 0x0E, 0xD3, 0x11, 0x80, 0xA9, 0x00, 0x60, 0x08, 0x14, 0x3E, 0x6F];

pub(super) struct TrackVolume {
    pub sequence: Obj,
    pub channels: u16,
    pub points: Vec<crate::ImportVolumePoint>,
}

impl<F: Read + Seek> Store<F> {
    pub(super) fn track_volume(&mut self, segment: &Obj, rate: Q) -> Result<Option<TrackVolume>> {
        if !segment.is(CLASS_OPERATION_GROUP) || segment.has(PID_OPERATION_RENDERING) {
            return Ok(None);
        }
        let Some(channels) = self.gain_operation_channels(segment)? else { return Ok(None) };
        let params = self.gain_parameters(segment)?;
        let [value] = params.as_slice() else { return Ok(None) };
        if !value.is(CLASS_VARYING_VALUE) || value.data(PID_PARAMETER_DEFINITION) != Some(AMPLITUDE.as_slice()) {
            return Ok(None);
        }
        let inputs = self.vector(segment, PID_OPERATION_INPUTS, "volume envelope inputs", true)?;
        let [sequence] = inputs.as_slice() else { return Err(fail("track volume automation requires one input Sequence")) };
        let length = segment.length()?;
        if !sequence.is(CLASS_SEQUENCE) || length <= 0 || sequence.length()? != length {
            return Err(fail("track volume automation requires a same-length sound Sequence"));
        }
        if !self.linear_interpolation(value)? {
            return Err(fail("only linear track volume interpolation is supported"));
        }
        let points = self.vector(value, PID_POINT_LIST, "volume automation points", true)?;
        if !(1..=crate::volume::MAX_SOURCE_VOLUME_POINTS).contains(&points.len()) {
            return Err(fail("invalid number of track volume points"));
        }
        let mut previous = None;
        let mut curve = Vec::with_capacity(points.len());
        for point in points {
            if !point.is(CLASS_CONTROL_POINT) {
                return Err(fail("invalid track volume control point"));
            }
            let t = point.rational(PID_POINT_TIME, "volume point time")?;
            if t.n < 0 || t.n > t.d || previous.is_some_and(|last: Q| !last.lt(t)) {
                return Err(fail("volume point times must be ordered within the operation"));
            }
            let time = Q::new(t.n * i128::from(length), t.d)?.div(rate)?.plan()?;
            let gain = Store::<F>::gain_amplitude(&point, PID_POINT_VALUE)?;
            curve.push(crate::ImportVolumePoint { time, gain });
            previous = Some(t);
        }
        Ok(Some(TrackVolume { sequence: sequence.clone(), channels, points: curve }))
    }
}

impl<F: Read + Seek> Store<F> {
    fn linear_interpolation(&self, value: &Obj) -> Result<bool> {
        let (_, interpolation) = value
            .props
            .get(&PID_INTERPOLATION)
            .filter(|(form, _)| *form == SF_WEAK_REF)
            .ok_or_else(|| fail("missing linear interpolation reference"))?;
        let index = usize::from(read_u16(interpolation, 0)?);
        Ok(self.weakrefs.get(index).and_then(|path| path.last()) == Some(&PID_INTERPOLATION_DEFINITIONS)
            && matches!(interpolation.as_slice(), [_, _, 0x01, 0x1b, 16, id @ ..] if id == LINEAR))
    }

    pub(super) fn check_linear_dissolve_curve(&mut self, group: &Obj) -> Result<()> {
        const LEVEL: [u8; 16] = [0x20, 0x23, 0x96, 0xe4, 0x67, 0x22, 0xd3, 0x11, 0x8a, 0x4c, 0x00, 0x50, 0x04, 0x0e, 0xf7, 0xd2];
        let err = || fail("only an optional linear 0-to-1 Level curve is supported on audio transitions");
        let params = self.gain_parameters(group)?;
        let [value] = params.as_slice() else { return Err(err()) };
        if !value.is(CLASS_VARYING_VALUE) || value.data(PID_PARAMETER_DEFINITION) != Some(LEVEL.as_slice()) || !self.linear_interpolation(value)? {
            return Err(err());
        }
        let points = self.vector(value, PID_POINT_LIST, "audio dissolve points", true)?;
        let [left, right] = points.as_slice() else { return Err(err()) };
        let is_endpoint = |point: &Obj, value: i32| -> Result<bool> {
            let time = point.rational(PID_POINT_TIME, "dissolve point time")?;
            Ok(point.is(CLASS_CONTROL_POINT)
                && time.n == time.d * i128::from(value)
                && Self::gain_amplitude(point, PID_POINT_VALUE)? == f64::from(value))
        };
        if !is_endpoint(left, 0)? || !is_endpoint(right, 1)? {
            return Err(err());
        }
        Ok(())
    }
}
