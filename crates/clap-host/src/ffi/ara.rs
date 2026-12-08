//! ARA 2 document bridge for explicitly authorized CLAP editors.

mod abi;
mod host;

use super::{Bundle, Instance, MAX_PLUGINS_PER_FACTORY, PortBuffers, ProcessInput};
use crate::ClapError;
use abi::{
    AssertFn, ClapExtension, ClapFactory, Configuration, ContextProperties, Document, DocumentInstance, DocumentProperties, EDITOR_VIEW, EditorView,
    ExtensionInstance, Factory, GENERATION, Host, ModificationProperties, PLAYBACK_RENDERER, Ref, RegionProperties, Selection, SequenceProperties,
    SourceProperties, Str,
};
use host::{ARCHIVE, AUDIO, Audio, MAX_ARCHIVE_BYTES, MODEL, ReaderArchive, WriterArchive};
use soundcraft_dsp::{SampleSource, Transport};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, ThreadId};

/// ARA placement expressed in seconds. The source span and the session placement are separate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AraPlacement {
    pub source_start: f64,
    pub timeline_start: f64,
    pub duration: f64,
}

/// Identity and immutable PCM for the source attached to an ARA editing document.
pub struct AraClip {
    pub name: String,
    pub source_id: String,
    pub modification_id: String,
    pub audio: Arc<dyn SampleSource>,
    pub placement: AraPlacement,
}

/// Plug-in document data and the identities it was saved against.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AraArchive {
    pub factory_id: String,
    pub archive_id: String,
    pub source_id: String,
    pub modification_id: String,
    pub bytes: Vec<u8>,
}

fn error(reason: impl Into<String>) -> ClapError {
    ClapError::Ara(reason.into())
}

// SAFETY contract: ptr is null or a live ARA versioned struct whose first field is
// a readable size, and the advertised bytes are actually readable for this call.
unsafe fn sized<T: Copy>(ptr: *const T) -> Option<T> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the first field of every accepted ARA table is a possibly unaligned usize.
    let size = unsafe { ptr.cast::<usize>().read_unaligned() };
    if size < size_of::<T>() {
        return None;
    }
    // SAFETY: size covers the required prefix and caller establishes the expected ABI type.
    Some(unsafe { ptr.read_unaligned() })
}

// These three callbacks may be queried on the main thread before the ARA library is initialized.
fn find_factory(bundle: &Bundle, plugin_id: &str) -> Option<(*const Factory, Factory)> {
    let raw = bundle.extra_factory::<ClapFactory>(c"org.ara-audio.ara.factory/2");
    // SAFETY: CLAP returns this exact table type for the requested factory ID.
    let entries = unsafe { raw.as_ref() }?;
    // SAFETY: pass the table pointer that these callbacks belong to.
    let count = unsafe { (entries.count?)(raw) }.min(MAX_PLUGINS_PER_FACTORY);
    for i in 0..count {
        // SAFETY: i is in the table's reported range, and an ID remains valid with the bundle.
        let id = unsafe { (entries.id?)(raw, i) };
        // SAFETY: a non-null descriptor ID is NUL-terminated for the bundle lifetime.
        if !id.is_null() && unsafe { CStr::from_ptr(id) }.to_bytes() == plugin_id.as_bytes() {
            // SAFETY: the matching ARA factory is live as long as the initialized CLAP bundle.
            let ptr = unsafe { (entries.factory?)(raw, i) };
            // SAFETY: this ID identifies a versioned ARA factory.
            return unsafe { sized(ptr) }.map(|table| (ptr, table));
        }
    }
    None
}

static LEASES: Mutex<Option<HashMap<usize, (ThreadId, usize)>>> = Mutex::new(None);
// ARA debug plug-ins may install an assertion callback by writing to this slot during
// initialization. We never read it in Rust. Published SDKs share this address across instances.
static mut ARA_ASSERT: AssertFn = None;

struct Lease {
    key: usize,
    uninitialize: unsafe extern "C" fn(),
    bundle: Arc<Bundle>,
}

impl Lease {
    fn open(bundle: Arc<Bundle>, ptr: *const Factory, factory: Factory) -> Result<Self, ClapError> {
        if !(factory.lowest..=factory.highest).contains(&GENERATION) {
            return Err(error("the editor does not support the ARA 2.0 final API"));
        }
        let (Some(initialize), Some(uninitialize)) = (factory.initialize, factory.uninitialize) else {
            return Err(error("the ARA factory cannot initialize"));
        };
        let mut guard = LEASES.lock().unwrap_or_else(PoisonError::into_inner);
        let leases = guard.get_or_insert_with(HashMap::new);
        let key = ptr.addr();
        let current = thread::current().id();
        if let Some((owner, count)) = leases.get_mut(&key) {
            if *owner != current {
                return Err(error("the ARA factory is already in use on another thread"));
            }
            *count += 1;
        } else {
            let config = Configuration { size: size_of::<Configuration>(), generation: GENERATION, assert_address: &raw mut ARA_ASSERT };
            // SAFETY: the API version is supported and the assertion address stays alive globally.
            unsafe { initialize(&config) };
            leases.insert(key, (current, 1));
        }
        Ok(Self { key, uninitialize, bundle })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut guard = LEASES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(leases) = guard.as_mut() else { return };
        let Some((_, count)) = leases.get_mut(&self.key) else { return };
        *count -= 1;
        if *count == 0 {
            // SAFETY: all documents and instances under this lease are destroyed and the bundle is live.
            unsafe { (self.uninitialize)() };
            leases.remove(&self.key);
        }
    }
}

fn cstring(value: &str, field: &str) -> Result<CString, ClapError> {
    CString::new(value).map_err(|_| error(format!("{field} contains a NUL byte")))
}

// SAFETY contract: ptr is a factory-owned NUL-terminated ID or null.
unsafe fn required_id(ptr: Str) -> Result<CString, ClapError> {
    if ptr.is_null() {
        return Err(error("the ARA factory omitted an identity"));
    }
    // SAFETY: pointers provided by the factory are valid for the bundle lifetime.
    let id = unsafe { CStr::from_ptr(ptr) };
    if id.is_empty() || id.to_str().is_err() {
        return Err(error("the ARA factory reported an invalid identity"));
    }
    Ok(id.to_owned())
}

/// A main-thread document with a companion CLAP instance and a single linked clip.
/// This bridge owns the editor view and archive. Its transient renderer is used only for audition.
pub struct AraEditor {
    plugin: Option<Instance>,
    view: Option<(Ref, EditorView)>,
    api: Document,
    document: Ref,
    context: Ref,
    sequence: Ref,
    source: Ref,
    modification: Ref,
    region: Ref,
    sample_rate: f64,
    frames: usize,
    placement: AraPlacement,
    name: CString,
    factory_id: CString,
    archive_id: CString,
    source_id: CString,
    modification_id: CString,
    _audio: Box<Audio>,
    _host: Box<Host>,
    model_changed: Box<AtomicBool>,
    lease: Lease,
    factory_ptr: *const Factory,
    plugin_id: String,
}

impl AraEditor {
    /// Open a document in an already trusted, explicitly selected CLAP bundle.
    /// Must be used on the application's CLAP main thread.
    pub fn open(path: &Path, plugin_id: &str, clip: AraClip) -> Result<Self, ClapError> {
        let frames = clip.audio.frames();
        let channels = clip.audio.num_channels();
        let rate = f64::from(clip.audio.sample_rate());
        if frames == 0
            || !(1..=2).contains(&channels)
            || (0..channels).any(|i| clip.audio.channel(i).is_none_or(|channel| channel.len() != frames))
            || !rate.is_finite()
            || !(1.0..=384_000.0).contains(&rate)
        {
            return Err(error("a non-empty mono or stereo source is required"));
        }
        validate_placement(clip.placement, frames, rate)?;
        let name = cstring(&clip.name, "clip name")?;
        let source_id = cstring(&clip.source_id, "source ID")?;
        let modification_id = cstring(&clip.modification_id, "modification ID")?;
        if source_id.is_empty() || modification_id.is_empty() {
            return Err(error("source and modification identities are required"));
        }
        let bundle = Bundle::load(path)?;
        let (factory_ptr, factory) = find_factory(&bundle, plugin_id).ok_or_else(|| error("the selected CLAP plug-in has no ARA factory"))?;
        // SAFETY: both ID pointers come from the live ARA factory.
        let (factory_id, archive_id) = unsafe { (required_id(factory.factory_id)?, required_id(factory.archive_id)?) };
        let lease = Lease::open(bundle.clone(), factory_ptr, factory)?;
        let plugin = bundle.instantiate(plugin_id)?;
        let audio = Box::new(Audio(clip.audio, channels));
        // The host controller refs are opaque markers. Callbacks take their actual context
        // from their individual source/reader/writer handle arguments, not these markers.
        let opaque = NonNull::<u8>::dangling().as_ptr().cast();
        let model_changed = Box::new(AtomicBool::new(false));
        let host = Box::new(Host {
            size: size_of::<Host>(),
            audio_ref: opaque,
            audio: &AUDIO,
            archive_ref: opaque,
            archive: &ARCHIVE,
            content: [null_mut(); 2],
            model_ref: std::ptr::from_ref(&*model_changed).cast_mut().cast(),
            model: &MODEL,
            playback: [null_mut(); 2],
        });
        let props = DocumentProperties { size: size_of::<DocumentProperties>(), name: name.as_ptr() };
        let create = factory.create.ok_or_else(|| error("the ARA factory cannot create a document"))?;
        // SAFETY: the factory is initialized and the stable host and properties are ABI-compatible.
        let instance = unsafe { sized(create(&*host, &props)) }.ok_or_else(|| error("the editor did not return a document controller"))?;
        // SAFETY: this points to the live controller's versioned vtable.
        let api = unsafe { sized(instance.interface) };
        let Some(api) = api.filter(|_| !instance.document.is_null()) else {
            // SAFETY: destroy is the first function of every ARA controller version.
            unsafe { destroy_incomplete(instance) };
            return Err(error("the editor returned an invalid ARA 2 document"));
        };
        let mut result = Self {
            plugin: Some(plugin),
            view: None,
            api,
            document: instance.document,
            context: null_mut(),
            sequence: null_mut(),
            source: null_mut(),
            modification: null_mut(),
            region: null_mut(),
            sample_rate: rate,
            frames,
            placement: clip.placement,
            name,
            factory_id,
            archive_id,
            source_id,
            modification_id,
            _audio: audio,
            _host: host,
            model_changed,
            lease,
            factory_ptr,
            plugin_id: plugin_id.to_owned(),
        };
        result.create_graph()?;
        let plugin = result.plugin.as_ref().ok_or_else(|| error("CLAP instance is unavailable"))?;
        let extension = result.bind(plugin, EDITOR_VIEW)?;
        // SAFETY: the bound instance retains the reported editor-view table.
        let view = unsafe { sized(extension.view_interface) }.ok_or_else(|| error("the plug-in did not provide an ARA editor view"))?;
        let select = view.select;
        if extension.editor_view.is_null() || select.is_none() {
            return Err(error("the ARA editor view cannot receive selection"));
        }
        result.view = Some((extension.editor_view, view));
        Ok(result)
    }

    fn bind(&self, plugin: &Instance, role: i32) -> Result<ExtensionInstance, ClapError> {
        let ptr = plugin.extension::<ClapExtension>(c"org.ara-audio.ara.pluginextension/2");
        // SAFETY: extension ID specifies this CLAP vtable.
        let ext = unsafe { ptr.as_ref() }.ok_or_else(|| error("the CLAP instance does not expose the ARA extension"))?;
        let (Some(get_factory), Some(bind)) = (ext.factory, ext.bind) else {
            return Err(error("incomplete CLAP ARA extension"));
        };
        // SAFETY: the instance is live, initialized, and owns the extension.
        if unsafe { get_factory(plugin.plugin) } != self.factory_ptr {
            return Err(error("the CLAP ARA extension reports a different factory"));
        }
        // SAFETY: bind happens once per instance, after CLAP init and before audio or GUI setup.
        unsafe { sized(bind(plugin.plugin, self.document, EDITOR_VIEW | PLAYBACK_RENDERER, role)) }
            .ok_or_else(|| error("the editor refused the ARA companion role"))
    }

    /// Render a bounded audition of the current linked region, without rewriting source audio.
    /// The view remains inactive. A separate CLAP playback renderer processes on an audio thread.
    pub fn render_preview(&self, start: i64, frames: usize, transport: impl Fn(i64) -> Transport + Send) -> Result<Vec<Vec<f32>>, ClapError> {
        const BLOCK: usize = 512;
        if frames == 0 || frames > (self.sample_rate * 30.) as usize {
            return Err(error("Integrated editor audition supports up to 30 seconds"));
        }
        let mut plugin = self.lease.bundle.instantiate(&self.plugin_id)?;
        let ext = self.bind(&plugin, PLAYBACK_RENDERER)?;
        // SAFETY: extension and table belong to the live playback instance.
        let table = unsafe { sized(ext.playback_interface) }.ok_or_else(|| error("The editor has no ARA playback renderer"))?;
        let add = table.add_region.ok_or_else(|| error("The ARA playback renderer cannot attach regions"))?;
        if ext.playback.is_null() {
            return Err(error("The editor did not provide an ARA playback renderer"));
        }
        // SAFETY: renderer is not active and this region belongs to its bound document.
        // Destroying this transient plug-in instance implicitly removes its attached regions.
        unsafe { add(ext.playback, self.region) };
        let input_ports = plugin.audio_ports(true)?;
        let output_ports = plugin.audio_ports(false)?;
        let (index, main) = output_ports
            .iter()
            .enumerate()
            .find(|(_, p)| p.main)
            .or_else(|| output_ports.iter().enumerate().next())
            .ok_or_else(|| error("The ARA playback renderer has no audio output"))?;
        let channels = main.channels as usize;
        if channels != self._audio.1 {
            return Err(error("The renderer output channel count does not match the linked source"));
        }
        let widths = |ports: &[crate::AudioPort]| ports.iter().map(|p| p.channels).collect::<Vec<_>>();
        let mut inputs = PortBuffers::new(&widths(&input_ports), BLOCK);
        let mut outputs = PortBuffers::new(&widths(&output_ports), BLOCK);
        plugin.request_offline_render().map_err(error)?;
        plugin.activate(self.sample_rate, 1, BLOCK as u32)?;
        if plugin.latency() != 0 {
            return Err(error("The renderer requires latency compensation, which audition does not support"));
        }
        thread::scope(|scope| {
            let plugin = &mut plugin;
            scope
                .spawn(move || {
                    let mut result = vec![Vec::with_capacity(frames); channels];
                    let run = (|| {
                        for cursor in (0..frames).step_by(BLOCK) {
                            let count = (frames - cursor).min(BLOCK);
                            let time = transport(start.saturating_add(cursor as i64));
                            for channel in 0..channels {
                                if let Some(buffer) = outputs.channel_mut(index, channel) {
                                    buffer[..count].fill(0.);
                                }
                            }
                            plugin.process(ProcessInput {
                                frames: count,
                                steady_time: cursor as i64,
                                inputs: &mut inputs,
                                outputs: &mut outputs,
                                events: &[],
                                offset: 0,
                                transport: Some(&time),
                            })?;
                            for (channel, samples) in result.iter_mut().enumerate() {
                                let output = outputs.channel(index, channel).ok_or_else(|| error("The renderer output channel disappeared"))?;
                                if output[..count].iter().any(|sample| !sample.is_finite()) {
                                    return Err(error("The renderer returned nonfinite audio samples"));
                                }
                                samples.extend_from_slice(&output[..count]);
                            }
                        }
                        Ok(result)
                    })();
                    // CLAP processing starts and stops on the same audio thread. Deactivation
                    // and instance destruction happen only after the join, back on the main thread.
                    plugin.stop_processing();
                    run
                })
                .join()
                .map_err(|_| error("Integrated editor audition did not complete"))?
        })
    }

    fn create_graph(&mut self) -> Result<(), ClapError> {
        let (Some(begin), Some(end), Some(context), Some(sequence), Some(source), Some(modification), Some(region), Some(enable)) = (
            self.api.begin,
            self.api.end,
            self.api.create_context,
            self.api.create_sequence,
            self.api.create_source,
            self.api.create_modification,
            self.api.create_region,
            self.api.enable_samples,
        ) else {
            return Err(error("incomplete ARA document editing interface"));
        };
        let lifecycle =
            [self.api.destroy_context, self.api.destroy_sequence, self.api.destroy_source, self.api.destroy_modification, self.api.destroy_region];
        if lifecycle.iter().any(Option::is_none)
            || matches!(
                (self.api.destroy, self.api.update_region, self.api.store, self.api.restore),
                (None, _, _, _) | (_, None, _, _) | (_, _, None, _) | (_, _, _, None)
            )
        {
            return Err(error("incomplete ARA document lifecycle interface"));
        }
        let cname = self.name.as_ptr();
        let context_props = ContextProperties { size: size_of::<ContextProperties>(), name: cname, order: 0, color: null() };
        let host_ref = |n: usize| std::ptr::without_provenance_mut(n);
        // SAFETY: all refs belong to this document, and property structs and names stay alive
        // through the calls. The four synthetic host refs are opaque and never dereferenced.
        unsafe {
            begin(self.document);
            self.context = context(self.document, host_ref(1), &context_props);
            if !self.context.is_null() {
                let props = SequenceProperties { size: size_of::<SequenceProperties>(), name: cname, order: 0, context: self.context, color: null() };
                self.sequence = sequence(self.document, host_ref(2), &props);
            }
            if !self.sequence.is_null() {
                let props = SourceProperties {
                    size: size_of::<SourceProperties>(),
                    name: cname,
                    persistent_id: self.source_id.as_ptr(),
                    frames: self.frames as i64,
                    rate: self.sample_rate,
                    channels: self._audio.1 as i32,
                    merits_f64: 0,
                    arrangement_kind: 0,
                    arrangement: null(),
                };
                self.source = source(self.document, std::ptr::from_ref(&*self._audio).cast_mut().cast(), &props);
            }
            if !self.source.is_null() {
                let props =
                    ModificationProperties { size: size_of::<ModificationProperties>(), name: cname, persistent_id: self.modification_id.as_ptr() };
                self.modification = modification(self.document, self.source, host_ref(3), &props);
            }
            if !self.modification.is_null() {
                self.region = region(self.document, self.modification, host_ref(4), &self.region_props(self.placement));
            }
            if !self.region.is_null() {
                enable(self.document, self.source, 1);
            }
            end(self.document);
        }
        if self.region.is_null() {
            return Err(error("the editor could not link the audio source to its playback region"));
        }
        Ok(())
    }

    fn region_props(&self, placement: AraPlacement) -> RegionProperties {
        RegionProperties {
            size: size_of::<RegionProperties>(),
            transformations: 0,
            source_start: placement.source_start,
            source_length: placement.duration,
            timeline_start: placement.timeline_start,
            timeline_length: placement.duration,
            context: self.context,
            sequence: self.sequence,
            name: self.name.as_ptr(),
            color: null(),
        }
    }

    /// Report the host's non-destructive clip bounds to the existing ARA region.
    pub fn set_placement(&mut self, placement: AraPlacement) -> Result<(), ClapError> {
        validate_placement(placement, self.frames, self.sample_rate)?;
        let (Some(begin), Some(end), Some(update)) = (self.api.begin, self.api.end, self.api.update_region) else {
            return Err(error("the editor cannot change clip placement"));
        };
        // SAFETY: both refs belong to the same live document and the properties outlive the call.
        unsafe {
            begin(self.document);
            update(self.document, self.region, &self.region_props(placement));
            end(self.document);
        }
        self.placement = placement;
        Ok(())
    }

    /// The placement most recently supplied to the editor.
    pub fn placement(&self) -> AraPlacement {
        self.placement
    }

    /// Open the companion GUI and synchronize its selection to the linked clip.
    pub fn open_window(&self, title: &str) -> Result<(), ClapError> {
        let plugin = self.plugin.as_ref().ok_or_else(|| error("CLAP instance is unavailable"))?;
        plugin.gui.open(title).map_err(error)?;
        if let Some((view, table)) = self.view
            && let Some(select) = table.select
        {
            let selection = Selection {
                size: size_of::<Selection>(),
                region_count: 1,
                regions: &self.region,
                sequence_count: 0,
                sequences: null(),
                range: null(),
            };
            // SAFETY: view belongs to the live CLAP instance, and selection uses its document's region.
            unsafe { select(view, &selection) };
        }
        Ok(())
    }

    pub fn window_is_open(&self) -> bool {
        self.plugin.as_ref().is_some_and(|plugin| plugin.gui.is_open())
    }

    pub fn close_window(&self) {
        if let Some(plugin) = &self.plugin {
            plugin.gui.close();
        }
    }

    /// Pump the CLAP editor and the ARA model's main-thread notifications.
    pub fn idle(&self) {
        if let Some(plugin) = &self.plugin {
            plugin.gui.idle();
        }
        if let Some(notify) = self.api.notify_model_updates {
            // SAFETY: document is live and not in an editing scope.
            unsafe { notify(self.document) };
        }
    }

    /// Whether the native document reported an edit since the last check.
    pub fn take_model_changed(&self) -> bool {
        self.model_changed.swap(false, Ordering::Relaxed)
    }

    pub fn save(&self) -> Result<AraArchive, ClapError> {
        let store = self.api.store.ok_or_else(|| error("the editor cannot save an ARA archive"))?;
        let mut archive = WriterArchive::default();
        // SAFETY: ARA borrows this writer only for the synchronous call; null filter stores all.
        let ok = unsafe { store(self.document, std::ptr::from_mut(&mut archive).cast(), null()) };
        if ok == 0 || archive.failed {
            return Err(error("ARA archive write failed"));
        }
        Ok(AraArchive {
            factory_id: self.factory_id.to_string_lossy().into_owned(),
            archive_id: self.archive_id.to_string_lossy().into_owned(),
            source_id: self.source_id.to_string_lossy().into_owned(),
            modification_id: self.modification_id.to_string_lossy().into_owned(),
            bytes: archive.bytes,
        })
    }

    pub fn restore(&mut self, archive: &AraArchive) -> Result<(), ClapError> {
        if archive.factory_id.as_bytes() != self.factory_id.as_bytes()
            || archive.archive_id.as_bytes() != self.archive_id.as_bytes()
            || archive.source_id.as_bytes() != self.source_id.as_bytes()
            || archive.modification_id.as_bytes() != self.modification_id.as_bytes()
        {
            return Err(error("the ARA archive does not match the editor, source and modification"));
        }
        if archive.bytes.len() > MAX_ARCHIVE_BYTES {
            return Err(error("the ARA archive exceeds the maximum size"));
        }
        let (Some(begin), Some(end), Some(restore)) = (self.api.begin, self.api.end, self.api.restore) else {
            return Err(error("the editor cannot restore an ARA archive"));
        };
        let mut reader = ReaderArchive { id: &self.archive_id, bytes: &archive.bytes, failed: false };
        // SAFETY: controller and all mapped objects are live. The synchronous restore borrows
        // the reader, and a null filter restores objects with matching persistent IDs.
        let ok = unsafe {
            begin(self.document);
            let ok = restore(self.document, std::ptr::from_mut(&mut reader).cast(), null());
            end(self.document);
            ok
        };
        if ok == 0 || reader.failed {
            return Err(error("the editor could not restore its ARA archive"));
        }
        Ok(())
    }
}

fn validate_placement(placement: AraPlacement, frames: usize, rate: f64) -> Result<(), ClapError> {
    if !placement.source_start.is_finite()
        || !placement.timeline_start.is_finite()
        || !placement.duration.is_finite()
        || placement.source_start < 0.0
        || placement.duration < 0.0
        || !(placement.timeline_start + placement.duration).is_finite()
        || (placement.source_start + placement.duration) * rate > frames as f64 + 1e-6
    {
        return Err(error("editor placement is outside the source or not finite"));
    }
    Ok(())
}

unsafe fn destroy_incomplete(instance: DocumentInstance) {
    #[repr(C)]
    #[cfg_attr(any(target_arch = "x86", target_arch = "x86_64"), repr(packed))]
    #[derive(Clone, Copy)]
    struct DestroyPrefix {
        size: usize,
        destroy: Option<unsafe extern "C" fn(Ref)>,
    }
    if !instance.document.is_null()
        // SAFETY: this is the first member of every published ARA controller table.
        && let Some(prefix) = unsafe { sized(instance.interface.cast::<DestroyPrefix>()) }
        && let Some(destroy) = prefix.destroy
    {
        // SAFETY: native controller is still live, with no graph objects or CLAP binding yet.
        unsafe { destroy(instance.document) };
    }
}

impl Drop for AraEditor {
    fn drop(&mut self) {
        // Once dropped, the companion GUI and its view can no longer query the document.
        drop(self.plugin.take());
        // SAFETY: each non-null object was created in this controller. The order removes
        // children before parents and stops sample access before freeing the host source.
        unsafe {
            if let (Some(begin), Some(end)) = (self.api.begin, self.api.end) {
                begin(self.document);
                for (object, remove) in [
                    (self.region, self.api.destroy_region),
                    (self.modification, self.api.destroy_modification),
                    (self.source, self.api.destroy_source),
                    (self.sequence, self.api.destroy_sequence),
                    (self.context, self.api.destroy_context),
                ] {
                    if !object.is_null()
                        && let Some(remove) = remove
                    {
                        remove(self.document, object);
                    }
                }
                end(self.document);
            }
            if let Some(destroy) = self.api.destroy {
                destroy(self.document);
            }
        }
    }
}
