use super::abi::{ArchiveHost, AudioHost, ModelHost, Ref, Str};
use soundcraft_dsp::SampleSource;
use std::ffi::{CString, c_void};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const MAX_ARCHIVE_BYTES: usize = 64 << 20;

pub(super) struct Audio(pub Arc<dyn SampleSource>, pub usize);

struct Reader {
    channels: Arc<dyn SampleSource>,
    count: usize,
    double: bool,
}

pub(super) static MODEL: ModelHost = ModelHost {
    size: size_of::<ModelHost>(),
    analysis,
    source_changed: content_changed,
    modification_changed: content_changed,
    region_changed: content_changed,
    document_changed,
};

extern "C" fn analysis(_: Ref, _: Ref, _: i32, _: f32) {}

unsafe extern "C" fn content_changed(host: Ref, _: Ref, _: *const c_void, _: i32) {
    // SAFETY: notifications use the same live model host context as document_changed.
    unsafe { document_changed(host) }
}

unsafe extern "C" fn document_changed(host: Ref) {
    // SAFETY: this is the stable flag owned by the controller's host.
    if let Some(changed) = unsafe { host.cast::<AtomicBool>().as_ref() } {
        changed.store(true, Ordering::Relaxed);
    }
}

pub(super) static AUDIO: AudioHost = AudioHost { size: size_of::<AudioHost>(), create: create_reader, read: read_samples, destroy: destroy_reader };

unsafe extern "C" fn create_reader(_: Ref, source: Ref, double: i32) -> Ref {
    // SAFETY: the plug-in passes back the Audio handle supplied at source creation. The
    // stable Audio is retained until the document is destroyed.
    let Some(source) = (unsafe { source.cast::<Audio>().as_ref() }) else { return null_mut() };
    Box::into_raw(Box::new(Reader { channels: source.0.clone(), count: source.1, double: double != 0 })).cast()
}

unsafe extern "C" fn read_samples(_: Ref, reader: Ref, start: i64, count: i64, buffers: *const Ref) -> i32 {
    // SAFETY: the plug-in supplies the live reader handle and exclusively writable buffers
    // (one per channel, at least count samples each, aligned for the requested sample width).
    let Some(reader) = (unsafe { reader.cast::<Reader>().as_ref() }) else { return 0 };
    let Ok(count) = usize::try_from(count) else { return 0 };
    if count == 0 {
        return 1;
    }
    let sample_size = if reader.double { size_of::<f64>() } else { size_of::<f32>() };
    if buffers.is_null() || count > isize::MAX as usize / sample_size {
        return 0;
    }
    // SAFETY: array has one entry per channel of the source, per the audio reader contract.
    let buffers = unsafe { std::slice::from_raw_parts(buffers, reader.count) };
    if buffers.iter().any(|buffer| buffer.is_null()) {
        return 0;
    }
    for (channel, &buffer) in buffers.iter().enumerate() {
        let Some(channel) = reader.channels.channel(channel) else { return 0 };
        if reader.double {
            // SAFETY: 64-bit output was requested for this reader.
            let output = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<f64>(), count) };
            copy_samples(channel, output, start);
        } else {
            // SAFETY: 32-bit output was requested for this reader.
            let output = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<f32>(), count) };
            copy_samples(channel, output, start);
        }
    }
    1
}

fn copy_samples<T: From<f32>>(source: &[f32], output: &mut [T], start: i64) {
    let lead = usize::try_from(start.unsigned_abs()).unwrap_or(usize::MAX);
    let (lead, offset) = if start < 0 { (lead.min(output.len()), 0) } else { (0, lead) };
    let valid = source.get(offset..).unwrap_or(&[]);
    let count = valid.len().min(output.len() - lead);
    output[..lead].fill_with(|| T::from(0.0));
    for (target, sample) in output[lead..lead + count].iter_mut().zip(valid) {
        *target = T::from(*sample);
    }
    output[lead + count..].fill_with(|| T::from(0.0));
}

unsafe extern "C" fn destroy_reader(_: Ref, reader: Ref) {
    if !reader.is_null() {
        // SAFETY: the plug-in returns the previously allocated reader once, after reads stop.
        drop(unsafe { Box::from_raw(reader.cast::<Reader>()) });
    }
}

pub(super) struct ReaderArchive<'a> {
    pub id: &'a CString,
    pub bytes: &'a [u8],
    pub failed: bool,
}

#[derive(Default)]
pub(super) struct WriterArchive {
    pub bytes: Vec<u8>,
    pub failed: bool,
}

pub(super) static ARCHIVE: ArchiveHost = ArchiveHost {
    size: size_of::<ArchiveHost>(),
    len: len_archive,
    read: read_archive,
    write: write_archive,
    store_progress: progress,
    restore_progress: progress,
    id: archive_id,
};

unsafe extern "C" fn len_archive(_: Ref, reader: Ref) -> usize {
    // SAFETY: reader is the host's live stack context for the synchronous restore call.
    unsafe { reader.cast::<ReaderArchive<'_>>().as_ref() }.map_or(0, |reader| reader.bytes.len())
}

unsafe extern "C" fn archive_id(_: Ref, reader: Ref) -> Str {
    // SAFETY: reader is the host's live stack context for the synchronous restore call.
    unsafe { reader.cast::<ReaderArchive<'_>>().as_ref() }.map_or(null(), |reader| reader.id.as_ptr())
}

unsafe extern "C" fn read_archive(_: Ref, reader: Ref, offset: usize, len: usize, buffer: *mut u8) -> i32 {
    // SAFETY: reader is the host's live stack context for the synchronous restore call.
    let Some(reader) = (unsafe { reader.cast::<ReaderArchive<'_>>().as_mut() }) else { return 0 };
    let Some(bytes) = offset.checked_add(len).and_then(|end| reader.bytes.get(offset..end)) else {
        reader.failed = true;
        return 0;
    };
    if len != 0 {
        if buffer.is_null() {
            reader.failed = true;
            return 0;
        }
        // SAFETY: the plug-in supplies a destination of len bytes not aliasing the host archive.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, len) };
    }
    1
}

unsafe extern "C" fn write_archive(_: Ref, writer: Ref, offset: usize, len: usize, buffer: *const u8) -> i32 {
    // SAFETY: writer is the host's exclusive stack context for the synchronous store call.
    let Some(writer) = (unsafe { writer.cast::<WriterArchive>().as_mut() }) else { return 0 };
    let Some(end) = offset.checked_add(len).filter(|end| *end <= MAX_ARCHIVE_BYTES) else {
        writer.failed = true;
        return 0;
    };
    if len == 0 {
        return 1;
    }
    if buffer.is_null() {
        writer.failed = true;
        return 0;
    }
    if end > writer.bytes.len() {
        if writer.bytes.try_reserve(end - writer.bytes.len()).is_err() {
            writer.failed = true;
            return 0;
        }
        writer.bytes.resize(end, 0);
    }
    // SAFETY: the plug-in supplies len readable bytes not aliasing the host archive.
    unsafe { std::ptr::copy_nonoverlapping(buffer, writer.bytes.as_mut_ptr().add(offset), len) };
    1
}

extern "C" fn progress(_: *mut c_void, _: f32) {}

#[cfg(test)]
mod tests {
    use super::copy_samples;

    #[test]
    fn out_of_bounds_samples_are_silent_for_extreme_positions() {
        let mut f32_samples = [1.; 4];
        let mut f64_samples = [1.; 4];
        copy_samples(&[2., 3., 4.], &mut f32_samples, -2);
        assert_eq!(f32_samples, [0., 0., 2., 3.]);
        copy_samples(&[2., 3., 4.], &mut f64_samples, 2);
        assert_eq!(f64_samples, [4., 0., 0., 0.]);
        copy_samples(&[2.], &mut f32_samples, i64::MIN);
        copy_samples(&[2.], &mut f64_samples, i64::MAX);
        assert_eq!(f32_samples, [0.; 4]);
        assert_eq!(f64_samples, [0.; 4]);
    }
}
