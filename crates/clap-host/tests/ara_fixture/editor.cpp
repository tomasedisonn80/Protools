// Original test plug-in. Compile against the public Celemony ARA and free-audio CLAP headers.
// Its archive is a diagnostic fixture format, not an implementation of any vendor's editor.
#include <ARACLAP.h>
#include <cassert>
#include <cmath>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <string>
#if defined(TEST_X11_EDITOR)
#include <X11/Xlib.h>
#include <X11/keysym.h>
#endif

using namespace ARA;

namespace {

constexpr char plugin_id[] = "org.soundcraft.fixture.ara";
constexpr char archive_id[] = "org.soundcraft.fixture.ara.archive";
bool initialized = false;
int documents = 0;
int bindings = 0;

template<class T>
T from(void *p) { return reinterpret_cast<T>(p); }

struct Inspect {
    double values[8]{};
    std::int32_t selected = 0;
    std::int32_t edit = 0;
};

struct Editor {
    explicit Editor(const ARADocumentControllerHostInstance *h) : host(h) { inspect.values[7] = 1.; }

    const ARADocumentControllerHostInstance *host;
    ARADocumentControllerInstance instance{};
    bool editing = false;
    bool pending = false;
    bool enabled = false;
    ARAAudioSourceHostRef audio{};
    ARAAudioReaderHostRef reader{};
    ARAAudioModificationHostRef modification_host{};
    double rate = 0.;
    std::string source_id;
    std::string modification_id;
    Inspect inspect{};
    int context{}, sequence{}, source{}, modification{}, region{};

    void read_source() {
        const auto *access = host->audioAccessControllerInterface;
        auto ref = host->audioAccessControllerHostRef;
        auto f = access->createAudioReaderForSource(ref, audio, kARAFalse);
        auto d = access->createAudioReaderForSource(ref, audio, kARATrue);
        assert(f && d);
        float left[4]{}, right[4]{};
        void *planes[] = {left, right};
        double dleft[3]{}, dright[3]{};
        void *double_planes[] = {dleft, dright};
        // Read the end first and the start second. Both cross the source boundary.
        assert(access->readAudioSamples(ref, d, 7, 3, double_planes));
        assert(access->readAudioSamples(ref, f, -1, 4, planes));
        assert(left[0] == 0.f && right[0] == 0.f);
        assert(dleft[1] == 0. && dleft[2] == 0. && dright[1] == 0. && dright[2] == 0.);
        inspect.values[3] = left[1];
        inspect.values[4] = right[3];
        inspect.values[5] = dleft[0];
        inspect.values[6] = dright[0];
        access->destroyAudioReader(ref, f);
        access->destroyAudioReader(ref, d);
    }

    void bounds(const ARAPlaybackRegionProperties *p) {
        assert(p->structSize == sizeof(*p));
        assert(p->regionSequenceRef == from<ARARegionSequenceRef>(&sequence));
        assert(p->durationInModificationTime == p->durationInPlaybackTime);
        inspect.values[0] = p->startInModificationTime;
        inspect.values[1] = p->startInPlaybackTime;
        inspect.values[2] = p->durationInPlaybackTime;
    }
};

Editor &editor(ARADocumentControllerRef ref) { return *reinterpret_cast<Editor *>(ref); }

struct Instance {
    clap_plugin_t plugin{};
    const clap_host_t *host = nullptr;
    ARAPlugInExtensionInstance extension{};
    Editor *document = nullptr;
    bool rendering = false;
    bool region_attached = false;
#if defined(TEST_X11_EDITOR)
    Display *display = nullptr;
    Window window = 0;
#endif
};

const ARADocumentControllerInterface controller = [] {
    ARADocumentControllerInterface api{};
    api.structSize = sizeof(api);
    api.destroyDocumentController = [](ARADocumentControllerRef ref) {
        auto &e = editor(ref);
        assert(!e.editing && !e.enabled && !e.context && !e.sequence && !e.modification && !e.region);
        delete &e;
        --documents;
    };
    api.beginEditing = [](ARADocumentControllerRef ref) {
        auto &e = editor(ref);
        assert(!e.editing);
        e.editing = true;
    };
    api.endEditing = [](ARADocumentControllerRef ref) {
        auto &e = editor(ref);
        assert(e.editing);
        e.editing = false;
    };
    api.notifyModelUpdates = [](ARADocumentControllerRef ref) {
        auto &e = editor(ref);
        assert(!e.editing);
        if (!e.pending) return;
        e.pending = false;
        if (const auto *model = e.host->modelUpdateControllerInterface)
            model->notifyAudioModificationContentChanged(
                e.host->modelUpdateControllerHostRef, e.modification_host, nullptr, 0);
    };
    api.createMusicalContext = [](ARADocumentControllerRef ref, ARAMusicalContextHostRef host, const ARAMusicalContextProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && p->structSize == sizeof(*p));
        e.context = 1;
        return from<ARAMusicalContextRef>(&e.context);
    };
    api.destroyMusicalContext = [](ARADocumentControllerRef ref, ARAMusicalContextRef context) {
        auto &e = editor(ref);
        assert(e.editing && !e.sequence && context == from<ARAMusicalContextRef>(&e.context));
        e.context = 0;
    };
    api.createRegionSequence = [](ARADocumentControllerRef ref, ARARegionSequenceHostRef host, const ARARegionSequenceProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && p->structSize == sizeof(*p));
        assert(p->musicalContextRef == from<ARAMusicalContextRef>(&e.context));
        e.sequence = 1;
        return from<ARARegionSequenceRef>(&e.sequence);
    };
    api.destroyRegionSequence = [](ARADocumentControllerRef ref, ARARegionSequenceRef sequence) {
        auto &e = editor(ref);
        assert(e.editing && !e.region && sequence == from<ARARegionSequenceRef>(&e.sequence));
        e.sequence = 0;
    };
    api.createAudioSource = [](ARADocumentControllerRef ref, ARAAudioSourceHostRef host, const ARAAudioSourceProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && p->structSize == sizeof(*p));
        assert(p->sampleCount == 8 && (p->sampleRate == 8. || p->sampleRate == 48000.) && p->channelCount == 2);
        e.audio = host;
        e.rate = p->sampleRate;
        e.source_id = p->persistentID;
        return from<ARAAudioSourceRef>(&e.source);
    };
    api.enableAudioSourceSamplesAccess = [](ARADocumentControllerRef ref, ARAAudioSourceRef source, ARABool enabled) {
        auto &e = editor(ref);
        assert(source == from<ARAAudioSourceRef>(&e.source));
        e.enabled = enabled != 0;
        const auto *a = e.host->audioAccessControllerInterface;
        auto host = e.host->audioAccessControllerHostRef;
        if (enabled) {
            e.read_source();
            e.reader = a->createAudioReaderForSource(host, e.audio, kARAFalse);
        } else if (e.reader) {
            a->destroyAudioReader(host, e.reader);
            e.reader = nullptr;
        }
    };
    api.destroyAudioSource = [](ARADocumentControllerRef ref, ARAAudioSourceRef source) {
        auto &e = editor(ref);
        assert(e.editing && !e.modification && source == from<ARAAudioSourceRef>(&e.source));
        if (e.reader) {
            e.host->audioAccessControllerInterface->destroyAudioReader(e.host->audioAccessControllerHostRef, e.reader);
            e.reader = nullptr;
        }
        e.enabled = false;
    };
    api.createAudioModification = [](ARADocumentControllerRef ref, ARAAudioSourceRef source, ARAAudioModificationHostRef host, const ARAAudioModificationProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && p->structSize == sizeof(*p));
        assert(source == from<ARAAudioSourceRef>(&e.source) && !e.source_id.empty());
        e.modification = 1;
        e.modification_host = host;
        e.modification_id = p->persistentID;
        return from<ARAAudioModificationRef>(&e.modification);
    };
    api.destroyAudioModification = [](ARADocumentControllerRef ref, ARAAudioModificationRef modification) {
        auto &e = editor(ref);
        assert(e.editing && !e.region && modification == from<ARAAudioModificationRef>(&e.modification));
        e.modification = 0;
    };
    api.createPlaybackRegion = [](ARADocumentControllerRef ref, ARAAudioModificationRef modification, ARAPlaybackRegionHostRef host, const ARAPlaybackRegionProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && e.modification && modification == from<ARAAudioModificationRef>(&e.modification));
        e.bounds(p);
        e.region = 1;
        return from<ARAPlaybackRegionRef>(&e.region);
    };
    api.updatePlaybackRegionProperties = [](ARADocumentControllerRef ref, ARAPlaybackRegionRef region, const ARAPlaybackRegionProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && region == from<ARAPlaybackRegionRef>(&e.region));
        e.bounds(p);
        e.inspect.edit = 17; // fixture-only edit state independent of the current host bounds
    };
    api.destroyPlaybackRegion = [](ARADocumentControllerRef ref, ARAPlaybackRegionRef region) {
        auto &e = editor(ref);
        assert(e.editing && region == from<ARAPlaybackRegionRef>(&e.region));
        e.region = 0;
    };
    api.storeObjectsToArchive = [](ARADocumentControllerRef ref, ARAArchiveWriterHostRef writer, const ARAStoreObjectsFilter *filter) -> ARABool {
        auto &e = editor(ref);
        assert(!e.editing && !filter);
        const auto *a = e.host->archivingControllerInterface;
        auto host = e.host->archivingControllerHostRef;
        const auto *data = reinterpret_cast<const ARAByte *>(&e.inspect);
        const auto split = sizeof(e.inspect.values);
        return a->writeBytesToArchive(host, writer, split, sizeof(Inspect) - split, data + split)
            && a->writeBytesToArchive(host, writer, 0, split, data);
    };
    api.restoreObjectsFromArchive = [](ARADocumentControllerRef ref, ARAArchiveReaderHostRef reader, const ARARestoreObjectsFilter *filter) -> ARABool {
        auto &e = editor(ref);
        assert(e.editing && !filter && e.enabled);
        const auto *a = e.host->archivingControllerInterface;
        auto host = e.host->archivingControllerHostRef;
        assert(std::strcmp(a->getDocumentArchiveID(host, reader), archive_id) == 0);
        Inspect stored{};
        if (a->getArchiveSize(host, reader) != sizeof(stored)
            || !a->readBytesFromArchive(host, reader, 0, sizeof(stored), reinterpret_cast<ARAByte *>(&stored)))
            return kARAFalse;
        e.inspect.edit = stored.edit;
        e.inspect.values[7] = stored.values[7];
        return kARATrue;
    };
    return api;
}();

const ARAFactory factory = [] {
    ARAFactory f{};
    f.structSize = sizeof(f);
    f.lowestSupportedApiGeneration = kARAAPIGeneration_2_0_Final;
    f.highestSupportedApiGeneration = kARAAPIGeneration_2_0_Final;
    f.factoryID = "org.soundcraft.fixture.ara.factory";
    f.documentArchiveID = archive_id;
    f.initializeARAWithConfiguration = [](const ARAInterfaceConfiguration *config) {
        assert(!initialized && config->desiredApiGeneration == kARAAPIGeneration_2_0_Final);
        assert(config->structSize == sizeof(*config) && config->assertFunctionAddress);
        // The published SDK permits a debug plug-in to write an assert function here.
        *config->assertFunctionAddress = [](ARAAssertCategory, const void *, const char *) {};
        initialized = true;
    };
    f.uninitializeARA = [] {
        assert(initialized && documents == 0 && bindings == 0);
        initialized = false;
    };
    f.createDocumentControllerWithDocument = [](const ARADocumentControllerHostInstance *host, const ARADocumentProperties *p) -> const ARADocumentControllerInstance * {
        assert(initialized && p->structSize == sizeof(*p) && p->name && *p->name);
        assert(host->structSize == sizeof(*host) && host->audioAccessControllerInterface && host->archivingControllerInterface);
        auto *e = new Editor{host};
        e->instance = {sizeof(ARADocumentControllerInstance), from<ARADocumentControllerRef>(e), &controller};
        ++documents;
        return &e->instance;
    };
    return f;
}();

const ARAEditorViewInterface view_api = {
    sizeof(ARAEditorViewInterface),
    [](ARAEditorViewRef ref, const ARAViewSelection *selection) {
        auto &e = *reinterpret_cast<Editor *>(ref);
        assert(selection->structSize == sizeof(*selection) && selection->playbackRegionRefsCount == 1);
        assert(selection->playbackRegionRefs[0] == from<ARAPlaybackRegionRef>(&e.region));
        ++e.inspect.selected;
    },
    nullptr
};

Instance &instance(const clap_plugin_t *plug) { return *static_cast<Instance *>(plug->plugin_data); }

const ARAPlaybackRendererInterface renderer_api = {
    sizeof(ARAPlaybackRendererInterface),
    [](ARAPlaybackRendererRef ref, ARAPlaybackRegionRef region) {
        auto &i = *reinterpret_cast<Instance *>(ref);
        assert(!i.rendering && !i.region_attached);
        assert(region == from<ARAPlaybackRegionRef>(&i.document->region));
        i.region_attached = true;
    },
    [](ARAPlaybackRendererRef ref, ARAPlaybackRegionRef region) {
        auto &i = *reinterpret_cast<Instance *>(ref);
        assert(!i.rendering && i.region_attached);
        assert(region == from<ARAPlaybackRegionRef>(&i.document->region));
        i.region_attached = false;
    }
};

int32_t render(const clap_plugin_t *plugin, const clap_process_t *p) {
    auto &i = instance(plugin);
    assert(i.rendering && i.document && i.region_attached && p->transport);
    auto &e = *i.document;
    assert(p->audio_outputs_count == 1 && p->audio_outputs[0].channel_count == 2 && !p->audio_inputs_count);
    assert(p->transport->flags & CLAP_TRANSPORT_IS_PLAYING);
    auto &audio = p->audio_outputs[0];
    const double time = double(p->transport->song_pos_seconds) / CLAP_SECTIME_FACTOR;
    const auto first = std::llround((e.inspect.values[0] + time - e.inspect.values[1]) * e.rate);
    void *planes[] = {audio.data32[0], audio.data32[1]};
    if (!e.host->audioAccessControllerInterface->readAudioSamples(e.host->audioAccessControllerHostRef, e.reader, first, p->frames_count, planes))
        return CLAP_PROCESS_ERROR;
    for (uint32_t c = 0; c < 2; ++c)
        for (uint32_t f = 0; f < p->frames_count; ++f)
            audio.data32[c][f] *= static_cast<float>(e.inspect.values[7]);
    return CLAP_PROCESS_CONTINUE;
}

const clap_plugin_audio_ports_t ports = {
    [](const clap_plugin_t *, bool input) -> uint32_t { return input ? 0 : 1; },
    [](const clap_plugin_t *, uint32_t index, bool input, clap_audio_port_info_t *port) {
        if (input || index) return false;
        *port = {};
        port->flags = CLAP_AUDIO_PORT_IS_MAIN;
        port->channel_count = 2;
        port->port_type = CLAP_PORT_STEREO;
        port->in_place_pair = CLAP_INVALID_ID;
        return true;
    }
};

const clap_ara_plugin_extension_t extension_api = {
    [](const clap_plugin_t *) { return &factory; },
    [](const clap_plugin_t *plugin, ARADocumentControllerRef doc, ARAPlugInInstanceRoleFlags known, ARAPlugInInstanceRoleFlags roles) -> const ARAPlugInExtensionInstance * {
        auto &i = *static_cast<Instance *>(plugin->plugin_data);
        assert(initialized && !i.document && known == (kARAEditorViewRole | kARAPlaybackRendererRole));
        assert(roles == kARAEditorViewRole || roles == kARAPlaybackRendererRole);
        i.document = &editor(doc);
        ++bindings;
        i.extension.structSize = sizeof(i.extension);
        if (roles == kARAEditorViewRole) {
            i.extension.editorViewRef = from<ARAEditorViewRef>(i.document);
            i.extension.editorViewInterface = &view_api;
        } else {
            i.extension.playbackRendererRef = from<ARAPlaybackRendererRef>(&i);
            i.extension.playbackRendererInterface = &renderer_api;
        }
        return &i.extension;
    }
};

#if defined(TEST_X11_EDITOR)
void gui_tick(const clap_plugin_t *plug) {
    auto &i = instance(plug);
    if (!i.display) return;
    while (XPending(i.display)) {
        XEvent event{};
        XNextEvent(i.display, &event);
        if (event.type == KeyPress && XLookupKeysym(&event.xkey, 0) == XK_g) {
            i.document->inspect.values[7] = i.document->inspect.values[7] == 1. ? 0.5 : 1.;
            i.document->pending = true;
        }
    }
    char info[128];
    const auto &values = i.document->inspect.values;
    std::snprintf(info, sizeof(info), "Source %.7fs | Timeline %.7fs | Gain %.1f | Press G", values[0], values[1], values[7]);
    XClearWindow(i.display, i.window);
    XDrawString(i.display, i.window, DefaultGC(i.display, DefaultScreen(i.display)), 12, 36, info, std::strlen(info));
    XFlush(i.display);
    i.host->request_callback(i.host);
}

const clap_plugin_gui_t gui_api = [] {
    clap_plugin_gui_t gui{};
    gui.is_api_supported = [](const clap_plugin_t *, const char *api, bool floating) {
        return floating && std::strcmp(api, CLAP_WINDOW_API_X11) == 0;
    };
    gui.create = [](const clap_plugin_t *plug, const char *, bool floating) {
        auto &i = instance(plug);
        if (!floating || !i.document || i.display) return false;
        i.display = XOpenDisplay(nullptr);
        if (!i.display) return false;
        const auto screen = DefaultScreen(i.display);
        i.window = XCreateSimpleWindow(i.display, RootWindow(i.display, screen), 50, 50, 360, 90, 1,
                                       BlackPixel(i.display, screen), WhitePixel(i.display, screen));
        XSelectInput(i.display, i.window, ExposureMask | KeyPressMask);
        return i.window != 0;
    };
    gui.destroy = [](const clap_plugin_t *plug) {
        auto &i = instance(plug);
        if (!i.display) return;
        if (i.window) XDestroyWindow(i.display, i.window);
        XCloseDisplay(i.display);
        i.display = nullptr;
        i.window = 0;
    };
    gui.suggest_title = [](const clap_plugin_t *plug, const char *title) {
        auto &i = instance(plug);
        XStoreName(i.display, i.window, title);
    };
    gui.show = [](const clap_plugin_t *plug) {
        auto &i = instance(plug);
        XMapRaised(i.display, i.window);
        XSync(i.display, False);
        XWindowAttributes attrs{};
        i.host->request_callback(i.host);
        return XGetWindowAttributes(i.display, i.window, &attrs) && attrs.map_state == IsViewable;
    };
    gui.hide = [](const clap_plugin_t *plug) {
        auto &i = instance(plug);
        XUnmapWindow(i.display, i.window);
        XFlush(i.display);
        return true;
    };
    return gui;
}();
#endif

const char *const features[] = {CLAP_PLUGIN_FEATURE_ARA_REQUIRED, nullptr};
const clap_plugin_descriptor_t descriptor = {
    CLAP_VERSION, plugin_id, "SoundCraft ARA fixture", "SoundCraft", "", "", "", "1", "", features
};

const clap_plugin_factory_t clap_factory = {
    [](const clap_plugin_factory_t *) -> std::uint32_t { return 1; },
    [](const clap_plugin_factory_t *, std::uint32_t index) { return index == 0 ? &descriptor : nullptr; },
    [](const clap_plugin_factory_t *, const clap_host_t *host, const char *id) -> const clap_plugin_t * {
        if (std::strcmp(id, plugin_id) != 0) return nullptr;
        auto *i = new Instance;
        i->host = host;
        i->plugin.desc = &descriptor;
        i->plugin.plugin_data = i;
        i->plugin.init = [](const clap_plugin_t *) { return true; };
        i->plugin.destroy = [](const clap_plugin_t *plugin) {
            auto *instance = static_cast<Instance *>(plugin->plugin_data);
            if (instance->document) --bindings;
            delete instance;
        };
        i->plugin.activate = [](const clap_plugin_t *plugin, double, uint32_t, uint32_t) {
            auto &i = instance(plugin);
            assert(i.region_attached && !i.rendering);
            i.rendering = true;
            return true;
        };
        i->plugin.deactivate = [](const clap_plugin_t *plugin) { instance(plugin).rendering = false; };
        i->plugin.process = render;
#if defined(TEST_X11_EDITOR)
        i->plugin.on_main_thread = gui_tick;
#endif
        i->plugin.get_extension = [](const clap_plugin_t *, const char *id) -> const void * {
#if defined(TEST_X11_EDITOR)
            if (std::strcmp(id, CLAP_EXT_GUI) == 0) return &gui_api;
#endif
            if (std::strcmp(id, CLAP_EXT_AUDIO_PORTS) == 0) return &ports;
            return std::strcmp(id, CLAP_EXT_ARA_PLUGINEXTENSION) == 0 ? &extension_api : nullptr;
        };
        return &i->plugin;
    }
};

const clap_ara_factory_t ara_factory = {
    [](const clap_ara_factory_t *) -> std::uint32_t { return 1; },
    [](const clap_ara_factory_t *, std::uint32_t i) { return i == 0 ? &factory : nullptr; },
    [](const clap_ara_factory_t *, std::uint32_t i) -> const char * { return i == 0 ? plugin_id : nullptr; }
};

} // namespace

extern "C" CLAP_EXPORT const clap_plugin_entry_t clap_entry = {
    CLAP_VERSION, [](const char *) { return true; }, [] {},
    [](const char *id) -> const void * {
        if (std::strcmp(id, CLAP_PLUGIN_FACTORY_ID) == 0) return &clap_factory;
        if (std::strcmp(id, CLAP_EXT_ARA_FACTORY) == 0) return &ara_factory;
        return nullptr;
    }
};
