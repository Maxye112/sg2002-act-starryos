#include <dlfcn.h>
#include <unistd.h>

#include <cstdlib>
#include <string>

namespace {

size_t Len(const char* s) {
  size_t n = 0;
  while (s && s[n]) ++n;
  return n;
}

void Say(const char* s) {
  if (!s) return;
  (void)write(STDERR_FILENO, s, Len(s));
  (void)write(STDERR_FILENO, "\n", 1);
}

void Say2(const char* a, const char* b) {
  (void)write(STDERR_FILENO, a, Len(a));
  (void)write(STDERR_FILENO, b ? b : "(null)", Len(b ? b : "(null)"));
  (void)write(STDERR_FILENO, "\n", 1);
}

}  // namespace

int main(int argc, char** argv) {
  Say("[probe] main_begin");
  const char* lib = argc > 1 ? argv[1] : "libcviruntime.so";
  Say2("[probe] dlopen_begin ", lib);
  void* handle = dlopen(lib, RTLD_NOW | RTLD_LOCAL);
  if (!handle) {
    Say2("[probe] dlopen_failed ", dlerror());
    return 2;
  }
  Say("[probe] dlopen_done");

  Say("[probe] dlsym_CVI_NN_RegisterModel_begin");
  void* symbol = dlsym(handle, "CVI_NN_RegisterModel");
  if (!symbol) {
    Say2("[probe] dlsym_failed ", dlerror());
    dlclose(handle);
    return 3;
  }
  Say("[probe] dlsym_CVI_NN_RegisterModel_done");

  Say("[probe] dlclose_begin");
  dlclose(handle);
  Say("[probe] dlclose_done");
  Say("[probe] main_done");
  return 0;
}
