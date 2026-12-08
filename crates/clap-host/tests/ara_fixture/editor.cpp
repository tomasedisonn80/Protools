// Original test plug-in. Compile against the public Celemony ARA and free-audio CLAP headers.
// Its archive is a diagnostic fixture format, not an implementation of any vendor's editor.
#include <ARACLAP.h>
#include <cassert>
#include <cstdint>
#include <cstring>
#include <string>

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
    explicit Editor(const ARADocumentControllerHostInstance *h) : host(h) {}

    const ARADocumentControllerHostInstance *host;
    ARADocumentControllerInstance instance{};
    bool editing = false;
    bool enabled = false;
    ARAAudioSourceHostRef audio{};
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
    ARAPlugInExtensionInstance extension{};
    Editor *document = nullptr;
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
        assert(p->sampleCount == 8 && p->sampleRate == 8. && p->channelCount == 2);
        e.audio = host;
        e.source_id = p->persistentID;
        return from<ARAAudioSourceRef>(&e.source);
    };
    api.enableAudioSourceSamplesAccess = [](ARADocumentControllerRef ref, ARAAudioSourceRef source, ARABool enabled) {
        auto &e = editor(ref);
        assert(source == from<ARAAudioSourceRef>(&e.source));
        e.enabled = enabled != 0;
        if (enabled) e.read_source();
    };
    api.destroyAudioSource = [](ARADocumentControllerRef ref, ARAAudioSourceRef source) {
        auto &e = editor(ref);
        assert(e.editing && !e.modification && source == from<ARAAudioSourceRef>(&e.source));
        e.enabled = false;
    };
    api.createAudioModification = [](ARADocumentControllerRef ref, ARAAudioSourceRef source, ARAAudioModificationHostRef host, const ARAAudioModificationProperties *p) {
        auto &e = editor(ref);
        assert(e.editing && host && p->structSize == sizeof(*p));
        assert(source == from<ARAAudioSourceRef>(&e.source) && !e.source_id.empty());
        e.modification = 1;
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

const clap_ara_plugin_extension_t extension_api = {
    [](const clap_plugin_t *) { return &factory; },
    [](const clap_plugin_t *plugin, ARADocumentControllerRef doc, ARAPlugInInstanceRoleFlags known, ARAPlugInInstanceRoleFlags roles) -> const ARAPlugInExtensionInstance * {
        auto &i = *static_cast<Instance *>(plugin->plugin_data);
        assert(initialized && !i.document && known == kARAEditorViewRole && roles == kARAEditorViewRole);
        i.document = &editor(doc);
        ++bindings;
        i.extension.structSize = sizeof(i.extension);
        i.extension.editorViewRef = from<ARAEditorViewRef>(i.document);
        i.extension.editorViewInterface = &view_api;
        return &i.extension;
    }
};

const char *const features[] = {CLAP_PLUGIN_FEATURE_ARA_REQUIRED, nullptr};
const clap_plugin_descriptor_t descriptor = {
    CLAP_VERSION, plugin_id, "SoundCraft ARA fixture", "SoundCraft", "", "", "", "1", "", features
};

const clap_plugin_factory_t clap_factory = {
    [](const clap_plugin_factory_t *) -> std::uint32_t { return 1; },
    [](const clap_plugin_factory_t *, std::uint32_t index) { return index == 0 ? &descriptor : nullptr; },
    [](const clap_plugin_factory_t *, const clap_host_t *, const char *id) -> const clap_plugin_t * {
        if (std::strcmp(id, plugin_id) != 0) return nullptr;
        auto *i = new Instance;
        i->plugin.desc = &descriptor;
        i->plugin.plugin_data = i;
        i->plugin.init = [](const clap_plugin_t *) { return true; };
        i->plugin.destroy = [](const clap_plugin_t *plugin) {
            auto *instance = static_cast<Instance *>(plugin->plugin_data);
            if (instance->document) --bindings;
            delete instance;
        };
        i->plugin.get_extension = [](const clap_plugin_t *, const char *id) -> const void * {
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
