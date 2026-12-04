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

    pub(crate) fn receive_linear_timecode(&mut self) {
        let rate = self.engine.session().frame_rate;
        let source = self.online_ltc_channel().map(|channel| (channel, rate));
        if self.ltc_source != source {
            self.ltc_source = source;
            self.ltc_chase_clock = None;
        }
        if source.is_some() {
            self.ensure_input();
        }
        let Some(recorder) = self.recorder.as_ref() else { return };
        recorder.configure_linear_timecode(source.map(|(channel, _)| channel), rate);
        if source.is_none() || self.engine.transport.recording {
            return;
        }

        let Some(report) = recorder.take_linear_timecode() else {
            let (numerator, denominator) = rate.rational();
            let timeout = 3.0 * denominator as f64 / numerator as f64;
            if self.ltc_chase_clock.is_some_and(|seen| self.uptime - seen > timeout) {
                recorder.configure_linear_timecode(None, rate);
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
