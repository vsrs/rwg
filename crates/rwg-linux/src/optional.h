// Each translation unit supplies a soname and a list of symbols. Keep the
// handle alive for callbacks. Never expose a partially loaded function table.
#include <dlfcn.h>
#include <pthread.h>

#define FIELD(name) __typeof__(&name) name;
static struct {
    RWG_SYMBOLS(FIELD)
} api;
#undef FIELD

static int loaded;
static void load_library(void) {
    void *lib = dlopen(RWG_LIBRARY, RTLD_LAZY | RTLD_LOCAL);
    if (!lib)
        return;
#define LOAD(name) if (!(api.name = dlsym(lib, #name))) { dlclose(lib); return; }
    RWG_SYMBOLS(LOAD)
#undef LOAD
    loaded = 1;
}

static int available(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, load_library);
    return loaded;
}
