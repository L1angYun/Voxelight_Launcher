/*
 * Native regression harness for the LWJGL Windows DllMain thread-detach crash.
 *
 * LWJGL 3.1.x to 3.3.4 core lwjgl.dll handles DLL_THREAD_DETACH through a global JavaVM
 * pointer that stays NULL until JNI_OnLoad runs. A thread that ends between LoadLibrary
 * and JNI_OnLoad therefore crashes the process (0xC0000005). This harness reproduces that
 * window without a JVM, and checks that the post-initialisation behaviour is unchanged.
 *
 * Usage:
 *   lwjgl_detach_race detach  <path\to\lwjgl.dll>   LoadLibrary, one thread starts and ends,
 *                                                   wait for it, FreeLibrary, exit 0.
 *   lwjgl_detach_race fakevm  <path\to\lwjgl.dll>   Same window, then JNI_OnLoad with a fake
 *                                                   JavaVM, then threads that end with and
 *                                                   without a JNIEnv, then JNI_OnUnload and
 *                                                   one more thread. Prints the JNI calls seen.
 *   lwjgl_detach_race postinit <path\to\lwjgl.dll>  As fakevm without step 1, so the stock library
 *                                                   can be compared after initialisation.
 *   lwjgl_detach_race tlsfail <path\to\lwjgl.dll>   Exhausts TLS indices, calls JNI_OnLoad,
 *                                                   prints its return value, ends a thread.
 *
 * Each mode is meant to run in its own child process; a crash shows up as the process exit
 * code. The harness writes one "RESULT ..." line on stdout when it gets to the end.
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include <jni.h>

typedef jint (JNICALL *OnLoadFn)(JavaVM *, void *);
typedef void (JNICALL *OnUnloadFn)(JavaVM *, void *);

static volatile LONG getEnvCalls = 0;
static volatile LONG detachCalls = 0;
static volatile LONG attachCalls = 0;
static DWORD attachedTls = TLS_OUT_OF_INDEXES; /* harness-side marker: "this thread is attached" */
static struct JNINativeInterface_ fakeEnvTable;
static JNIEnv fakeEnv = &fakeEnvTable;

static jint JNICALL FakeDestroyJavaVM(JavaVM *vm) { (void)vm; return JNI_ERR; }

static jint JNICALL FakeAttachCurrentThread(JavaVM *vm, void **penv, void *args) {
    (void)vm; (void)args;
    InterlockedIncrement(&attachCalls);
    *penv = &fakeEnv;
    return JNI_OK;
}

static jint JNICALL FakeDetachCurrentThread(JavaVM *vm) {
    (void)vm;
    InterlockedIncrement(&detachCalls);
    return JNI_OK;
}

static jint JNICALL FakeGetEnv(JavaVM *vm, void **penv, jint version) {
    (void)vm; (void)version;
    InterlockedIncrement(&getEnvCalls);
    if (attachedTls != TLS_OUT_OF_INDEXES && TlsGetValue(attachedTls) != NULL) {
        *penv = &fakeEnv;
        return JNI_OK;
    }
    *penv = NULL;
    return JNI_EDETACHED;
}

static struct JNIInvokeInterface_ fakeInvoke = {
    NULL, NULL, NULL,
    FakeDestroyJavaVM,
    FakeAttachCurrentThread,
    FakeDetachCurrentThread,
    FakeGetEnv,
    FakeAttachCurrentThread /* AttachCurrentThreadAsDaemon */
};
static JavaVM fakeVM = &fakeInvoke;

static DWORD WINAPI EndAtOnce(LPVOID arg) {
    (void)arg;
    return 0;
}

static DWORD WINAPI EndAttached(LPVOID arg) {
    (void)arg;
    TlsSetValue(attachedTls, (LPVOID)1); /* the fake VM now reports a JNIEnv for this thread */
    return 0;
}

static int RunThread(LPTHREAD_START_ROUTINE fn) {
    HANDLE t = CreateThread(NULL, 0, fn, NULL, 0, NULL);
    if (t == NULL) {
        return 0;
    }
    DWORD wait = WaitForSingleObject(t, INFINITE);
    CloseHandle(t);
    return wait == WAIT_OBJECT_0;
}

static HMODULE Load(const char *path) {
    HMODULE h = LoadLibraryExA(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (h == NULL) {
        printf("LOADFAIL %lu\n", GetLastError());
        fflush(stdout);
        ExitProcess(2);
    }
    return h;
}

static int ModeDetach(const char *path) {
    HMODULE h = Load(path);
    if (!RunThread(EndAtOnce)) {
        return 3;
    }
    FreeLibrary(h);
    printf("RESULT mode=detach survived=1\n");
    return 0;
}

static int ModeFakeVM(const char *path, int early) {
    HMODULE h = Load(path);
    OnLoadFn onLoad = (OnLoadFn)(void *)GetProcAddress(h, "JNI_OnLoad");
    OnUnloadFn onUnload = (OnUnloadFn)(void *)GetProcAddress(h, "JNI_OnUnload");
    LONG g0, g1, g2, g3, d2, d3;
    jint version;
    if (onLoad == NULL || onUnload == NULL) {
        printf("NOEXPORT JNI_OnLoad=%p JNI_OnUnload=%p\n", (void *)onLoad, (void *)onUnload);
        return 4;
    }
    attachedTls = TlsAlloc();
    if (attachedTls == TLS_OUT_OF_INDEXES) {
        return 5;
    }

    /* 1. thread ends between LoadLibrary and JNI_OnLoad: must not reach the VM (stock crashes here) */
    if (early && !RunThread(EndAtOnce)) {
        return 3;
    }
    g0 = getEnvCalls;

    /* 2. JNI_OnLoad with the fake VM */
    version = onLoad(&fakeVM, NULL);

    /* 3. after initialisation, a thread without a JNIEnv ends: stock behaviour asks the VM once */
    if (!RunThread(EndAtOnce)) return 3;
    g1 = getEnvCalls;

    /* 4. a thread the VM reports as attached ends: stock behaviour detaches it */
    if (!RunThread(EndAttached)) return 3;
    g2 = getEnvCalls;
    d2 = detachCalls;

    /* 5. after JNI_OnUnload (TLS index freed), a thread ends */
    onUnload(&fakeVM, NULL);
    if (!RunThread(EndAttached)) return 3;
    g3 = getEnvCalls;
    d3 = detachCalls;

    FreeLibrary(h);
    printf("RESULT mode=%s onload=0x%lx getenv_before_onload=%ld getenv_after_plain_exit=%ld getenv_after_attached_exit=%ld detach_after_attached_exit=%ld getenv_after_unload=%ld detach_after_unload=%ld attach=%ld\n",
           early ? "fakevm" : "postinit", (unsigned long)version, g0, g1 - g0, g2 - g1, d2, g3 - g2, d3 - d2, attachCalls);
    return 0;
}

static int ModeTlsFail(const char *path) {
    static DWORD taken[4096];
    int n = 0;
    HMODULE h = Load(path);
    OnLoadFn onLoad = (OnLoadFn)(void *)GetProcAddress(h, "JNI_OnLoad");
    jint version;
    LONG g;
    if (onLoad == NULL) {
        return 4;
    }
    for (;;) {
        DWORD i = TlsAlloc();
        if (i == TLS_OUT_OF_INDEXES || n == 4096) {
            break;
        }
        taken[n++] = i;
    }
    version = onLoad(&fakeVM, NULL);
    while (n > 0) {
        TlsFree(taken[--n]);
    }
    if (!RunThread(EndAtOnce)) return 3;
    g = getEnvCalls;
    FreeLibrary(h);
    printf("RESULT mode=tlsfail onload=0x%lx getenv_after_exit=%ld\n", (unsigned long)version, g);
    return 0;
}

/* Report where an access violation happens (module and offset), then let it crash as usual. */
static LONG CALLBACK ReportFault(PEXCEPTION_POINTERS info) {
    if (info->ExceptionRecord->ExceptionCode == EXCEPTION_ACCESS_VIOLATION) {
        char line[512];
        char name[MAX_PATH] = "?";
        HMODULE mod = NULL;
        DWORD written;
        void *pc = info->ExceptionRecord->ExceptionAddress;
        int n;
        if (GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, (LPCSTR)pc, &mod)) {
            GetModuleFileNameA(mod, name, MAX_PATH);
        }
        n = _snprintf_s(line, sizeof(line), _TRUNCATE, "FAULT code=0x%08lX module=%s offset=0x%llX access=%llu address=0x%llX\n",
                        info->ExceptionRecord->ExceptionCode,
                        strrchr(name, '\\') ? strrchr(name, '\\') + 1 : name,
                        (unsigned long long)((ULONG_PTR)pc - (ULONG_PTR)mod),
                        (unsigned long long)info->ExceptionRecord->ExceptionInformation[0],
                        (unsigned long long)info->ExceptionRecord->ExceptionInformation[1]);
        if (n < 0) {
            n = (int)strlen(line);
        }
        WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), line, (DWORD)n, &written, NULL);
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

int main(int argc, char **argv) {
    /* no error dialog for the expected crash; the exit code carries it */
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    AddVectoredExceptionHandler(1, ReportFault);
    if (argc != 3) {
        fprintf(stderr, "usage: %s detach|fakevm|postinit|tlsfail <lwjgl.dll>\n", argv[0]);
        return 64;
    }
    setvbuf(stdout, NULL, _IONBF, 0);
    if (strcmp(argv[1], "detach") == 0) {
        return ModeDetach(argv[2]);
    }
    if (strcmp(argv[1], "fakevm") == 0) {
        return ModeFakeVM(argv[2], 1);
    }
    if (strcmp(argv[1], "postinit") == 0) {
        return ModeFakeVM(argv[2], 0);
    }
    if (strcmp(argv[1], "tlsfail") == 0) {
        return ModeTlsFail(argv[2]);
    }
    return 64;
}
