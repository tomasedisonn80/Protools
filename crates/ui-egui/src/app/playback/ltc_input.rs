use super::SoundApp;
use crate::localization::text;
use soundcraft_time::Timecode;

impl SoundApp {
    pub(super) fn online_ltc_channel(&self) -> Option<u16> {
        let session = self.engine.session();
        session.edit.flag("options.transport_online").then(|| soundcraft_model::linear_timecode_input::source(session)).flatten()
    }

    pub(super) fn online_external_timecode(&self) -> bool {
        self.online_ltc_channel().is_some() || self.online_timecode_source().is_some()
    }

    pub(super) fn waiting_for_external_timecode(&self) -> Option<&'static str> {
        if self.online_ltc_channel().is_some() {
            self.ltc_chase_clock.is_none().then_some("Waiting for Linear Timecode")
        } else {
            (self.online_timecode_source().is_some() && !self.midi_chase_started).then_some("Waiting for MIDI Timecode")
        }
    }

    pub(crate) fn picture_reference_enabled(&self) -> bool {
        self.engine.session().edit.flag(soundcraft_model::linear_timecode_input::PICTURE_REFERENCE)
    }

    pub(crate) fn picture_reference_status(&self) -> Option<(&'static str, Option<soundcraft_time::Samples>)> {
        match self.picture_ltc {
            Some((position, Some(_))) => Some(("Picture reference locked", Some(position))),
            Some((_, None)) => Some(("Waiting for picture reference", None)),
            None => None,
        }
    }

    fn update_picture_reference(&mut self, report: Option<soundcraft_playback::linear_timecode_input::Report>, timeout: f64) {
        let Some((position, seen)) = self.picture_ltc else { return };
        let Some(report) = report else {
            if seen.is_some_and(|seen| self.uptime - seen > timeout) {
                self.picture_ltc = Some((position, None));
            }
            return;
        };
        let valid = !report.discontinuity && report.consecutive >= 2;
        let next = report.frame.filter(|_| valid).and_then(|frame| self.timecode_position(frame + 1, report.rate));
        if let Some(at) = next.filter(|at| (0..=soundcraft_time::MAX_POSITION).contains(at)) {
            self.picture_ltc = Some((at, Some(self.uptime)));
        } else {
            self.picture_ltc = Some((position, None));
        }
    }

    pub(crate) fn receive_linear_timecode(&mut self) {
        let rate = self.engine.session().frame_rate;
        let chase = self.online_ltc_channel();
        if self.picture_reference_enabled() {
            if self.picture_ltc.is_none() {
                self.picture_ltc = Some((self.picture_position(), None));
            }
        } else {
            self.picture_ltc = None;
        }
        let picture = self.picture_ltc.and_then(|_| soundcraft_model::linear_timecode_input::source(self.engine.session()));
        let source = chase.or(picture).map(|channel| (channel, rate));
        if self.ltc_source != source {
            self.ltc_source = source;
            self.ltc_chase_clock = None;
            if let Some((at, _)) = self.picture_ltc {
                self.picture_ltc = Some((at, None));
            }
        }
        if source.is_some() {
            self.ensure_input();
        }
        let report = self.recorder.as_ref().and_then(|recorder| {
            recorder.configure_linear_timecode(source.map(|(channel, _)| channel), rate);
            recorder.take_linear_timecode()
        });
        let (numerator, denominator) = rate.rational();
        let timeout = 3.0 * denominator as f64 / numerator as f64;
        self.update_picture_reference(report, timeout);
        if chase.is_none() {
            self.ltc_chase_clock = None;
        }
        if chase.is_none() || self.engine.transport.recording {
            return;
        }

        let Some(report) = report else {
            if self.ltc_chase_clock.is_some_and(|seen| self.uptime - seen > timeout) {
                if let Some(recorder) = &self.recorder {
                    recorder.configure_linear_timecode(None, rate);
                }
                self.ltc_chase_clock = None;
                self.stop_play();
                self.ui.status = text("Linear Timecode signal lost. Waiting for a stable signal.").into();
            }
            return;
        };
        if report.discontinuity {
            if self.ltc_chase_clock.take().is_some() {
                self.stop_play();
            }
            self.ui.status = text("Linear Timecode discontinuity. Waiting for a stable signal.").into();
            return;
        }
        let Some(frame) = report.frame else { return };
        if self.ltc_chase_clock.is_some() {
            self.ltc_chase_clock = Some(self.uptime);
            return;
        }
        if report.consecutive < 2 {
            return;
        }
        // The sync word ends the labeled frame. The next one is at the input when it is decoded.
        let Some(at) = self.timecode_position(frame + 1, report.rate).filter(|at| (0..=soundcraft_time::MAX_POSITION).contains(at)) else {
            self.ui.status = text("Incoming Linear Timecode is outside the session timeline.").into();
            return;
        };
        self.ltc_chase_clock = Some(self.uptime);
        self.start_play(at, None, None);
        let address = Timecode::from_frames(frame, report.rate).format(report.rate);
        self.ui.status = crate::localized_format!("Linear Timecode synchronized at {address}", address = address);
    }
}
