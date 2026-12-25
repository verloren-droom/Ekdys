#include <errno.h>
#include <fcntl.h>
#include <jni.h>
#include <signal.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

JNIEXPORT jboolean JNICALL
Java_com_benfach_ekdys_client_AccountTransport_protectInput(JNIEnv *env, jobject self) {
    (void)env;
    (void)self;
    struct rlimit cap = {0, 0};
    return setrlimit(RLIMIT_CORE, &cap) == 0 && getrlimit(RLIMIT_CORE, &cap) == 0 &&
           cap.rlim_cur == 0 && cap.rlim_max == 0;
}

/* The trusted adapter owns every descriptor. No passwords or keys enter argv. */
JNIEXPORT jint JNICALL
Java_com_benfach_ekdys_client_AccountTransport_startChild(
        JNIEnv *env, jobject self, jstring executable, jstring selection, jint mode,
        jint input, jint output, jint keeper, jstring temporary) {
    (void)self;
    if (mode < 0 || mode > 3 || input < 3 || (output >= 0 && output < 3) ||
        (keeper >= 0 && keeper < 3) || ((mode == 1 || mode == 3) && keeper >= 0)) return -1;
    const char *program = (*env)->GetStringUTFChars(env, executable, NULL);
    if (program == NULL) return -1;
    const char *parameter = (*env)->GetStringUTFChars(env, selection, NULL);
    const char *scratch = parameter ? (*env)->GetStringUTFChars(env, temporary, NULL) : NULL;
    int discard = open("/dev/null", O_WRONLY | O_CLOEXEC);
    pid_t child = -1;
    if (scratch && discard >= 3) {
        char *flag = keeper < 0 ? NULL : "--protected-approvals";
        char *gui[] = {(char *)program, "gui", (char *)parameter, flag, NULL};
        char *account[] = {(char *)program, "server", mode == 3 ? "manage-public" : mode == 1 ? "register-public" : "connect-public-account",
                           (char *)parameter, flag, NULL};
        char *const environment[] = {"LANG=en_US.UTF-8", (char *)scratch, NULL};
        pid_t parent = getpid();
        child = fork();
        if (child == 0) {
            if (prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) != 0 || getppid() != parent ||
                dup2(input, STDIN_FILENO) < 0 || dup2(output < 0 ? discard : output, STDOUT_FILENO) < 0 ||
                dup2(keeper < 0 ? discard : keeper, STDERR_FILENO) < 0) _exit(126);
            execve(program, mode == 2 ? gui : account, environment);
            _exit(127);
        }
    }
    if (discard >= 0) close(discard);
    if (scratch) (*env)->ReleaseStringUTFChars(env, temporary, scratch);
    if (parameter) (*env)->ReleaseStringUTFChars(env, selection, parameter);
    (*env)->ReleaseStringUTFChars(env, executable, program);
    return child;
}

JNIEXPORT jboolean JNICALL
Java_com_benfach_ekdys_client_AccountTransport_awaitExit(JNIEnv *env, jobject self, jint child) {
    (void)env;
    (void)self;
    if (child <= 0) return JNI_FALSE;
    siginfo_t observed = {0};
    int result;
    do {
        result = waitid(P_PID, (id_t)child, &observed, WEXITED | WNOWAIT);
    } while (result < 0 && errno == EINTR);
    return result == 0 && observed.si_pid == child;
}

JNIEXPORT jint JNICALL
Java_com_benfach_ekdys_client_AccountTransport_collectExit(JNIEnv *env, jobject self, jint child) {
    (void)env;
    (void)self;
    if (child <= 0) return -1;
    int status = 0;
    pid_t result;
    do {
        result = waitpid(child, &status, 0);
    } while (result < 0 && errno == EINTR);
    if (result != child) return -1;
    if (WIFEXITED(status)) return WEXITSTATUS(status);
    if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
    return -1;
}
