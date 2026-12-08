/* Original test fixture. Implements the public ALSA external-control ABI against a
   virtual clock circuit sampled at 384 kHz. It is not a real hardware driver. */
#include <alsa/asoundlib.h>
#include <alsa/control_external.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { SOURCE = 1, LOCKED, MEASURED, WORD_ENABLED, WORD_RATE };
enum { CAPTURE_RATE = 384000, CAPTURE_SAMPLES = 3840 };

struct fixture {
    snd_ctl_ext_t ext;
    unsigned source;
    long enabled;
    long rate;
};

static struct fixture *device(snd_ctl_ext_t *ext) { return ext->private_data; }

static const char *labels[] = {
    "", "Clock Source", "External Clock Locked", "Measured Input Rate",
    "Word Clock Output", "Word Clock Rate"
};

static int path(char *buf, size_t capacity, const char *name) {
    const char *folder = getenv("SOUNDCRAFT_TEST_CLOCK_DIR");
    int size = folder ? snprintf(buf, capacity, "%s/%s", folder, name) : -1;
    return size >= 0 && (size_t)size < capacity ? 0 : -EINVAL;
}

static void load_registers(struct fixture *f) {
    char name[4096];
    if (path(name, sizeof(name), "registers") < 0) return;
    FILE *file = fopen(name, "r");
    if (!file) return;
    unsigned source;
    long enabled, rate;
    if (fscanf(file, "%u %ld %ld", &source, &enabled, &rate) == 3) {
        f->source = source;
        f->enabled = enabled;
        f->rate = rate;
    }
    fclose(file);
}

static int save_registers(struct fixture *f) {
    char name[4096];
    if (path(name, sizeof(name), "registers") < 0) return -EINVAL;
    FILE *file = fopen(name, "w");
    if (!file) return -errno;
    int n = fprintf(file, "%u %ld %ld", f->source, f->enabled, f->rate);
    int status = fclose(file);
    return n > 0 && status == 0 ? 0 : -EIO;
}

/* Sample the clock input independently. The control reports a frequency only when it sees
   enough ordered rising edges at a stable interval. */
static long measured(void) {
    char name[4096];
    if (path(name, sizeof(name), "word-in.pcm") < 0) return 0;
    FILE *file = fopen(name, "rb");
    if (!file) return 0;
    int last = -1, first = -1, count = 0, prev = 0, min = CAPTURE_SAMPLES, max = 0;
    for (int i = 0; i < CAPTURE_SAMPLES; ++i) {
        int sample = fgetc(file);
        if (sample == EOF) break;
        if (sample > 127 && !prev) {
            if (first < 0) first = i;
            if (last >= 0) {
                int dt = i - last;
                if (dt < min) min = dt;
                if (dt > max) max = dt;
            }
            last = i;
            count++;
        }
        prev = sample > 127;
    }
    fclose(file);
    return count >= 8 && max - min <= 1 && last > first ? (long)CAPTURE_RATE * (count - 1) / (last - first) : 0;
}

static int output_line(struct fixture *f) {
    char name[4096];
    if (path(name, sizeof(name), "word-out.pcm") < 0) return -EINVAL;
    FILE *file = fopen(name, "wb");
    if (!file) return -errno;
    unsigned char line[CAPTURE_SAMPLES];
    for (unsigned i = 0; i < CAPTURE_SAMPLES; ++i) {
        unsigned phase = (unsigned long)i * (unsigned long)f->rate % CAPTURE_RATE;
        line[i] = f->enabled && phase < CAPTURE_RATE / 2 ? 255 : 0;
    }
    size_t n = fwrite(line, 1, sizeof(line), file);
    int status = fclose(file);
    return n == sizeof(line) && status == 0 ? 0 : -EIO;
}

static void close_fixture(snd_ctl_ext_t *ext) { free(device(ext)); }
static int list_count(snd_ctl_ext_t *ext) { (void)ext; return WORD_RATE; }

static int list_item(snd_ctl_ext_t *ext, unsigned offset, snd_ctl_elem_id_t *id) {
    (void)ext;
    if (offset >= WORD_RATE) return -EINVAL;
    snd_ctl_elem_id_set_interface(id, SND_CTL_ELEM_IFACE_MIXER);
    snd_ctl_elem_id_set_numid(id, offset + 1);
    snd_ctl_elem_id_set_name(id, labels[offset + 1]);
    return 0;
}

static snd_ctl_ext_key_t key_for(snd_ctl_ext_t *ext, const snd_ctl_elem_id_t *id) {
    (void)ext;
    unsigned index = snd_ctl_elem_id_get_numid(id);
    if (index > 0 && index <= WORD_RATE) return index;
    const char *name = snd_ctl_elem_id_get_name(id);
    for (index = 1; index <= WORD_RATE; ++index) {
        if (strcmp(name, labels[index]) == 0) return index;
    }
    return SND_CTL_EXT_KEY_NOT_FOUND;
}

static int attributes(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, int *type, unsigned *access, unsigned *count) {
    (void)ext;
    if (key < SOURCE || key > WORD_RATE) return -EINVAL;
    *count = 1;
    *type = key == SOURCE ? SND_CTL_ELEM_TYPE_ENUMERATED :
        key == LOCKED || key == WORD_ENABLED ? SND_CTL_ELEM_TYPE_BOOLEAN : SND_CTL_ELEM_TYPE_INTEGER;
    *access = key == LOCKED || key == MEASURED ? SND_CTL_EXT_ACCESS_READ : SND_CTL_EXT_ACCESS_READWRITE;
    return 0;
}

static int integer_info(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *min, long *max, long *step) {
    (void)ext;
    *min = 0;
    *max = key == LOCKED || key == WORD_ENABLED ? 1 : 192000;
    *step = 1;
    return 0;
}

static int enum_info(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, unsigned *count) {
    (void)ext; (void)key; *count = 2; return 0;
}

static int enum_name(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, unsigned item, char *dst, size_t size) {
    (void)ext; (void)key;
    if (item > 1) return -EINVAL;
    snprintf(dst, size, "%s", item ? "Word Clock" : "Internal");
    return 0;
}

static int read_int(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *out) {
    struct fixture *f = device(ext);
    switch (key) {
        case LOCKED: *out = f->source != 0 && measured() > 0; break;
        case MEASURED: *out = measured(); break;
        case WORD_ENABLED: *out = f->enabled; break;
        case WORD_RATE: *out = f->rate; break;
        default: return -EINVAL;
    }
    return 0;
}

static int write_int(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *input) {
    struct fixture *f = device(ext);
    if (key == WORD_RATE && (*input == 48000 || *input == 96000)) f->rate = *input;
    else if (key == WORD_ENABLED && (*input == 0 || *input == 1)) f->enabled = *input;
    else return -EINVAL;
    int status = output_line(f);
    if (status >= 0) status = save_registers(f);
    return status < 0 ? status : 1;
}

static int read_enum(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, unsigned *out) {
    (void)key; *out = device(ext)->source; return 0;
}
static int write_enum(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, unsigned *input) {
    (void)key;
    if (*input > 1) return -EINVAL;
    struct fixture *f = device(ext);
    f->source = *input;
    int status = save_registers(f);
    return status < 0 ? status : 1;
}

static const snd_ctl_ext_callback_t callbacks = {
    .close = close_fixture, .elem_count = list_count, .elem_list = list_item, .find_elem = key_for,
    .get_attribute = attributes, .get_integer_info = integer_info, .get_enumerated_info = enum_info,
    .get_enumerated_name = enum_name, .read_integer = read_int, .write_integer = write_int,
    .read_enumerated = read_enum, .write_enumerated = write_enum
};

SND_CTL_PLUGIN_DEFINE_FUNC(dex_clock) {
    (void)root; (void)conf;
    struct fixture *f = calloc(1, sizeof(*f));
    if (!f) return -ENOMEM;
    f->ext.version = SND_CTL_EXT_VERSION;
    f->ext.card_idx = 0;
    snprintf(f->ext.id, sizeof(f->ext.id), "DexClock");
    snprintf(f->ext.driver, sizeof(f->ext.driver), "DexClock");
    snprintf(f->ext.name, sizeof(f->ext.name), "Instrumented Clock");
    snprintf(f->ext.longname, sizeof(f->ext.longname), "Instrumented Codex-Dex Word Clock fixture");
    snprintf(f->ext.mixername, sizeof(f->ext.mixername), "Clock");
    f->ext.poll_fd = -1;
    f->ext.callback = &callbacks;
    f->ext.private_data = f;
    f->rate = 48000;
    load_registers(f);
    int status = snd_ctl_ext_create(&f->ext, name, mode);
    if (status < 0) { free(f); return status; }
    *handlep = f->ext.handle;
    return 0;
}

SND_CTL_PLUGIN_SYMBOL(dex_clock);
