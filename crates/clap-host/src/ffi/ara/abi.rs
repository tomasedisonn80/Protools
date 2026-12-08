//! Narrow bindings for the published ARA 2 C interface and CLAP companion API.
//! Reference: Celemony/ARA_API, revision 65ec5c5 (Apache-2.0). No SDK is needed at build time.

use clap_sys::plugin::clap_plugin;
use std::ffi::{c_char, c_void};

pub(super) type Ref = *mut c_void;
pub(super) type Str = *const c_char;
type Action = Option<unsafe extern "C" fn(Ref)>;
type Remove = Option<unsafe extern "C" fn(Ref, Ref)>;
type Create<P> = Option<unsafe extern "C" fn(Ref, Ref, *const P) -> Ref>;
type CreateChild<P> = Option<unsafe extern "C" fn(Ref, Ref, Ref, *const P) -> Ref>;
type Update<P> = Option<unsafe extern "C" fn(Ref, Ref, *const P)>;
type Archive = Option<unsafe extern "C" fn(Ref, Ref, *const c_void) -> i32>;
type Unused = Option<unsafe extern "C" fn()>;
pub(super) type AssertFn = Option<unsafe extern "C" fn(i32, *const c_void, Str)>;

pub(super) const GENERATION: i32 = 4;
pub(super) const EDITOR_VIEW: i32 = 4;
pub(super) const PLAYBACK_RENDERER: i32 = 1;

// CLAP's extensions use the platform C layout, not ARA's historical packing.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ClapFactory {
    pub count: Option<unsafe extern "C" fn(*const Self) -> u32>,
    pub factory: Option<unsafe extern "C" fn(*const Self, u32) -> *const Factory>,
    pub id: Option<unsafe extern "C" fn(*const Self, u32) -> Str>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ClapExtension {
    pub factory: Option<unsafe extern "C" fn(*const clap_plugin) -> *const Factory>,
    pub bind: Option<unsafe extern "C" fn(*const clap_plugin, Ref, i32, i32) -> *const ExtensionInstance>,
}

// ARA uses pack(1) on x86 and pack(8) on ARM. All fields here have alignment <= 8.
macro_rules! ara_struct {
    ($($decl:tt)*) => {
        #[repr(C)]
        #[cfg_attr(any(target_arch = "x86", target_arch = "x86_64"), repr(packed))]
        #[derive(Clone, Copy)]
        pub(super) struct $($decl)*
    };
}

ara_struct! {
    Factory {
        pub size: usize,
        pub lowest: i32,
        pub highest: i32,
        pub factory_id: Str,
        pub initialize: Option<unsafe extern "C" fn(*const Configuration)>,
        pub uninitialize: Option<unsafe extern "C" fn()>,
        pub name: Str,
        pub manufacturer: Str,
        pub url: Str,
        pub version: Str,
        pub create: Option<unsafe extern "C" fn(*const Host, *const DocumentProperties) -> *const DocumentInstance>,
        pub archive_id: Str,
        pub compatible_count: usize,
        pub compatible_ids: *const Str,
        pub content_count: usize,
        pub content_types: *const i32,
        pub transformations: i32,
    }
}

ara_struct! {
    Configuration {
        pub size: usize,
        pub generation: i32,
        pub assert_address: *mut AssertFn,
    }
}

ara_struct! {
    DocumentInstance {
        pub size: usize,
        pub document: Ref,
        pub interface: *const Document,
    }
}

// Prefix through storeObjectsToArchive (inclusive). Each unused slot is one C
// function pointer. A table is read only after checking structSize covers it.
ara_struct! {
    Document {
        pub size: usize,
        pub destroy: Action,
        pub get_factory: Unused,
        pub begin: Action,
        pub end: Action,
        pub notify_model_updates: Action,
        pub legacy_archive: [Unused; 3],
        pub update_document: Unused,
        pub create_context: Create<ContextProperties>,
        pub unused_context: [Unused; 2],
        pub destroy_context: Remove,
        pub create_source: Create<SourceProperties>,
        pub unused_source: [Unused; 2],
        pub enable_samples: Option<unsafe extern "C" fn(Ref, Ref, i32)>,
        pub deactivate_source: Unused,
        pub destroy_source: Remove,
        pub create_modification: CreateChild<ModificationProperties>,
        pub unused_modification: [Unused; 3],
        pub destroy_modification: Remove,
        pub create_region: CreateChild<RegionProperties>,
        pub update_region: Update<RegionProperties>,
        pub destroy_region: Remove,
        pub content: [Unused; 14],
        pub create_sequence: Create<SequenceProperties>,
        pub update_sequence: Unused,
        pub destroy_sequence: Remove,
        pub region_head_tail: Unused,
        pub restore: Archive,
        pub store: Archive,
    }
}

ara_struct! {
    DocumentProperties {
        pub size: usize,
        pub name: Str,
    }
}

ara_struct! {
    ContextProperties {
        pub size: usize,
        pub name: Str,
        pub order: i32,
        pub color: *const c_void,
    }
}

ara_struct! {
    SequenceProperties {
        pub size: usize,
        pub name: Str,
        pub order: i32,
        pub context: Ref,
        pub color: *const c_void,
    }
}

ara_struct! {
    SourceProperties {
        pub size: usize,
        pub name: Str,
        pub persistent_id: Str,
        pub frames: i64,
        pub rate: f64,
        pub channels: i32,
        pub merits_f64: i32,
        pub arrangement_kind: i32,
        pub arrangement: *const c_void,
    }
}

ara_struct! {
    ModificationProperties {
        pub size: usize,
        pub name: Str,
        pub persistent_id: Str,
    }
}

ara_struct! {
    RegionProperties {
        pub size: usize,
        pub transformations: i32,
        pub source_start: f64,
        pub source_length: f64,
        pub timeline_start: f64,
        pub timeline_length: f64,
        pub context: Ref,
        pub sequence: Ref,
        pub name: Str,
        pub color: *const c_void,
    }
}

ara_struct! {
    Host {
        pub size: usize,
        pub audio_ref: Ref,
        pub audio: *const AudioHost,
        pub archive_ref: Ref,
        pub archive: *const ArchiveHost,
        pub content: [Ref; 2],
        pub model_ref: Ref,
        pub model: *const ModelHost,
        pub playback: [Ref; 2],
    }
}

type ContentChanged = unsafe extern "C" fn(Ref, Ref, *const c_void, i32);

ara_struct! {
    ModelHost {
        pub size: usize,
        pub analysis: extern "C" fn(Ref, Ref, i32, f32),
        pub source_changed: ContentChanged,
        pub modification_changed: ContentChanged,
        pub region_changed: ContentChanged,
        pub document_changed: unsafe extern "C" fn(Ref),
    }
}

ara_struct! {
    AudioHost {
        pub size: usize,
        pub create: unsafe extern "C" fn(Ref, Ref, i32) -> Ref,
        pub read: unsafe extern "C" fn(Ref, Ref, i64, i64, *const Ref) -> i32,
        pub destroy: unsafe extern "C" fn(Ref, Ref),
    }
}

ara_struct! {
    ArchiveHost {
        pub size: usize,
        pub len: unsafe extern "C" fn(Ref, Ref) -> usize,
        pub read: unsafe extern "C" fn(Ref, Ref, usize, usize, *mut u8) -> i32,
        pub write: unsafe extern "C" fn(Ref, Ref, usize, usize, *const u8) -> i32,
        pub store_progress: extern "C" fn(Ref, f32),
        pub restore_progress: extern "C" fn(Ref, f32),
        pub id: unsafe extern "C" fn(Ref, Ref) -> Str,
    }
}

ara_struct! {
    ExtensionInstance {
        pub size: usize,
        pub legacy: [Ref; 2],
        pub playback: Ref,
        pub playback_interface: *const PlaybackRenderer,
        pub editor_renderer: [Ref; 2],
        pub editor_view: Ref,
        pub view_interface: *const EditorView,
    }
}

ara_struct! {
    PlaybackRenderer {
        pub size: usize,
        pub add_region: Remove,
        pub remove_region: Remove,
    }
}

ara_struct! {
    EditorView {
        pub size: usize,
        pub select: Option<unsafe extern "C" fn(Ref, *const Selection)>,
        pub hide: Unused,
    }
}

ara_struct! {
    Selection {
        pub size: usize,
        pub region_count: usize,
        pub regions: *const Ref,
        pub sequence_count: usize,
        pub sequences: *const Ref,
        pub range: *const c_void,
    }
}
