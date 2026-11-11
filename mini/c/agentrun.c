/*
 * agentrun — 명령 하나를 실행하고 감시하는 실행기.
 *
 *   agentrun [--timeout 초] [--cwd 경로] [--log 파일] -- 명령 [인자...]
 *
 * 하는 일
 *  1. fork + execvp 로 명령을 실행한다(쉘을 거치지 않는다).
 *  2. 자식을 새 프로세스 그룹(setpgid)에 넣어, 손자 프로세스까지 한 번에 신호를 보낼 수 있게 한다.
 *  3. 자식의 stdout/stderr 를 pipe 로 받고 poll 로 동시에 읽어 줄 단위로 처리한다.
 *  4. 모든 일을 JSON Lines(한 줄에 이벤트 하나)로 표준 출력(과 --log 파일)에 쓴다.
 *  5. 시간 초과면 그룹에 SIGTERM, agentrun 이 SIGINT/SIGTERM 을 받으면 그 신호를 그룹에 그대로
 *     전달한다. 어느 쪽이든 3초 뒤에도 살아 있으면 SIGKILL 을 보낸다.
 *
 * 종료 코드: 자식의 종료 코드 그대로. 시간 초과 124, 실행 실패 127,
 *           자식이 신호로 끝났으면 128 + 신호 번호.
 */
#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "json_out.h"

#define MAX_LINE (64 * 1024)  /* 한 줄 최대 길이(이보다 "길면" 자른다) */
/* 줄 버퍼 크기: MAX_LINE 바이트 + 넘침을 알아챌 1바이트 + CRLF 의 '\r' 1바이트 */
#define LINE_BUF (MAX_LINE + 2)
#define KILL_GRACE 3.0        /* SIGTERM 후 SIGKILL 까지 기다리는 시간(초) */
#define LEFTOVER_WAIT 0.5     /* 자식이 끝난 뒤 남은 출력을 기다리는 시간(초) */

static volatile sig_atomic_t g_stop_signal = 0; /* 받은 SIGINT/SIGTERM 번호 */
static FILE *g_log = NULL;
static jbuf g_ev; /* 이벤트 한 줄을 만드는 버퍼 */

static void on_signal(int sig)
{
    g_stop_signal = sig;
}

static double now_wall(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

static double now_mono(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

/* g_ev 에 만든 이벤트 한 줄을 표준 출력과 로그 파일에 쓴다. */
static void emit(void)
{
    jbuf_append(&g_ev, "\n", 1);
    fwrite(g_ev.data, 1, g_ev.len, stdout);
    fflush(stdout);
    if (g_log) {
        fwrite(g_ev.data, 1, g_ev.len, g_log);
        fflush(g_log);
    }
    jbuf_reset(&g_ev);
}

static void emit_error(const char *message)
{
    jbuf_puts(&g_ev, "{\"type\":\"error\",\"message\":");
    jbuf_string(&g_ev, message, strlen(message));
    jbuf_puts(&g_ev, "}");
    emit();
}

/* ---------- 출력 스트림(stdout/stderr) 처리 ---------- */

typedef struct {
    int fd;            /* 읽는 쪽 파이프. 닫혔으면 -1 */
    const char *name;  /* "stdout" 또는 "stderr" */
    char *buf;         /* 아직 줄바꿈이 오지 않은 바이트 */
    size_t len;
    int discarding;    /* 너무 긴 줄의 나머지를 버리는 중 */
} stream_t;

static void emit_line(stream_t *st, size_t len, int truncated)
{
    /* CRLF 의 \r 은 뗀다. 잘린 조각의 끝은 줄 끝이 아니므로 그대로 둔다. */
    if (!truncated && len > 0 && st->buf[len - 1] == '\r')
        len--;
    jbuf_printf(&g_ev, "{\"type\":\"out\",\"stream\":\"%s\",\"ts\":%.3f,\"line\":",
                st->name, now_wall());
    jbuf_string(&g_ev, st->buf, len);
    if (truncated)
        jbuf_puts(&g_ev, ",\"truncated\":true");
    jbuf_puts(&g_ev, "}");
    emit();
}

/* UTF-8 글자가 중간에서 잘리지 않도록 자를 위치를 앞으로 당긴다. */
static size_t utf8_safe_cut(const char *buf, size_t len)
{
    size_t i = len;
    while (i > 0 && ((unsigned char)buf[i - 1] & 0xC0) == 0x80)
        i--;                       /* 이어지는 바이트(10xxxxxx)를 건너뛴다 */
    if (i == 0)
        return len;
    unsigned char lead = (unsigned char)buf[i - 1];
    size_t need = 1;
    if ((lead & 0xE0) == 0xC0) need = 2;
    else if ((lead & 0xF0) == 0xE0) need = 3;
    else if ((lead & 0xF8) == 0xF0) need = 4;
    if ((i - 1) + need > len)      /* 마지막 글자가 덜 들어왔다 */
        return i - 1;
    return len;
}

static void feed(stream_t *st, const char *data, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        char c = data[i];
        if (c == '\n') {
            if (!st->discarding)
                emit_line(st, st->len, 0);
            st->len = 0;
            st->discarding = 0;
        } else if (!st->discarding) {
            st->buf[st->len++] = c;
            /* MAX_LINE 을 넘었다. 단, 정확히 MAX_LINE 바이트 + '\r' 이면 다음이 '\n'(CRLF)일 수
             * 있으므로 한 바이트 더 본다. 버퍼에는 LINE_BUF 바이트까지만 들어온다. */
            if (st->len > MAX_LINE &&
                !(st->len == MAX_LINE + 1 && st->buf[MAX_LINE] == '\r')) {
                emit_line(st, utf8_safe_cut(st->buf, MAX_LINE), 1);
                st->len = 0;
                st->discarding = 1; /* 이 줄의 나머지는 버린다 */
            }
        }
    }
}

static void close_stream(stream_t *st)
{
    if (st->fd < 0)
        return;
    if (st->len > 0 && !st->discarding)
        emit_line(st, st->len, 0); /* 줄바꿈 없이 끝난 마지막 줄 */
    st->len = 0;
    close(st->fd);
    st->fd = -1;
}

/* ---------- 프로세스 그룹 ---------- */

static void signal_group(pid_t pgid, int sig)
{
    kill(-pgid, sig); /* 그룹이 이미 없으면(ESRCH) 무시한다 */
}

static int group_alive(pid_t pgid)
{
    return kill(-pgid, 0) == 0;
}

/* ---------- 자식 쪽 ---------- */

/* 자식이 exec 하기 전 실패하면 부모에게 알리는 내용 */
typedef struct {
    int stage; /* 1 = chdir 실패, 2 = execvp 실패 */
    int err;   /* errno */
} exec_report;

static void child_main(char **cmd, const char *cwd, int out_w, int err_w, int report_w)
{
    setpgid(0, 0); /* 새 프로세스 그룹의 대표가 된다 */

    signal(SIGINT, SIG_DFL);
    signal(SIGTERM, SIG_DFL);
    signal(SIGPIPE, SIG_DFL);

    int devnull = open("/dev/null", O_RDONLY);
    if (devnull >= 0) {
        dup2(devnull, STDIN_FILENO);
        close(devnull);
    }
    dup2(out_w, STDOUT_FILENO);
    dup2(err_w, STDERR_FILENO);
    close(out_w);
    close(err_w);

    exec_report r = {0, 0};
    if (cwd && chdir(cwd) != 0) {
        r.stage = 1;
        r.err = errno;
    } else {
        execvp(cmd[0], cmd);
        r.stage = 2;
        r.err = errno;
    }
    ssize_t ignored = write(report_w, &r, sizeof r);
    (void)ignored;
    _exit(127);
}

/* ---------- main ---------- */

static void usage(void)
{
    fputs("사용법: agentrun [--timeout 초] [--cwd 경로] [--log 파일] -- 명령 [인자...]\n", stderr);
}

int main(int argc, char **argv)
{
    double timeout = 0; /* 0 이면 제한 없음 */
    const char *cwd = NULL;
    const char *log_path = NULL;
    int cmd_index = -1;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--") == 0) {
            cmd_index = i + 1;
            break;
        } else if (strcmp(argv[i], "--timeout") == 0 && i + 1 < argc) {
            char *end = NULL;
            timeout = strtod(argv[++i], &end);
            if (!end || *end != '\0' || timeout < 0) {
                fprintf(stderr, "잘못된 --timeout 값: %s\n", argv[i]);
                return 2;
            }
        } else if (strcmp(argv[i], "--cwd") == 0 && i + 1 < argc) {
            cwd = argv[++i];
        } else if (strcmp(argv[i], "--log") == 0 && i + 1 < argc) {
            log_path = argv[++i];
        } else {
            usage();
            return 2;
        }
    }
    if (cmd_index < 0 || cmd_index >= argc) {
        usage();
        return 2;
    }
    char **cmd = &argv[cmd_index];

    jbuf_init(&g_ev);
    if (log_path) {
        g_log = fopen(log_path, "a");
        if (!g_log) {
            fprintf(stderr, "로그 파일을 열 수 없습니다: %s (%s)\n", log_path, strerror(errno));
            jbuf_free(&g_ev);
            return 2;
        }
        /* 실행할 명령에 로그 파일이 열린 채 넘어가지 않게 한다. */
        fcntl(fileno(g_log), F_SETFD, FD_CLOEXEC);
    }

    /* 취소 신호: SA_RESTART 를 쓰지 않아 poll 이 EINTR 로 바로 깨어난다. */
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_signal;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

    int out_pipe[2], err_pipe[2], report_pipe[2];
    if (pipe(out_pipe) != 0 || pipe(err_pipe) != 0 || pipe(report_pipe) != 0) {
        emit_error("파이프를 만들 수 없습니다");
        return 127;
    }
    /* exec 가 성공하면 report_pipe 쓰기 쪽이 자동으로 닫힌다(FD_CLOEXEC). */
    fcntl(report_pipe[1], F_SETFD, FD_CLOEXEC);

    double started = now_mono();
    pid_t pid = fork();
    if (pid < 0) {
        emit_error("프로세스를 만들 수 없습니다(fork 실패)");
        return 127;
    }
    if (pid == 0) {
        close(out_pipe[0]);
        close(err_pipe[0]);
        close(report_pipe[0]);
        child_main(cmd, cwd, out_pipe[1], err_pipe[1], report_pipe[1]);
    }

    /* 부모 */
    setpgid(pid, pid); /* 자식과 경쟁하지 않도록 부모에서도 한 번 더 설정 */
    close(out_pipe[1]);
    close(err_pipe[1]);
    close(report_pipe[1]);

    /* exec 결과 확인: 0바이트(EOF)면 exec 성공 */
    exec_report rep;
    ssize_t got;
    do {
        got = read(report_pipe[0], &rep, sizeof rep);
    } while (got < 0 && errno == EINTR);
    close(report_pipe[0]);

    if (got == (ssize_t)sizeof rep) {
        char msg[1024];
        if (rep.stage == 1)
            snprintf(msg, sizeof msg, "작업 폴더로 이동할 수 없습니다: %s (%s)", cwd, strerror(rep.err));
        else
            snprintf(msg, sizeof msg, "명령을 실행할 수 없습니다: %s (%s)", cmd[0], strerror(rep.err));
        emit_error(msg);
        int st;
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
        close(out_pipe[0]);
        close(err_pipe[0]);
        jbuf_printf(&g_ev, "{\"type\":\"exit\",\"code\":127,\"signal\":null,\"timed_out\":false,\"duration\":%.3f}",
                    now_mono() - started);
        emit();
        if (g_log) fclose(g_log);
        jbuf_free(&g_ev);
        return 127;
    }

    jbuf_printf(&g_ev, "{\"type\":\"start\",\"pid\":%ld,\"ts\":%.3f}", (long)pid, now_wall());
    emit();

    stream_t streams[2] = {
        {out_pipe[0], "stdout", malloc(LINE_BUF), 0, 0},
        {err_pipe[0], "stderr", malloc(LINE_BUF), 0, 0},
    };
    if (!streams[0].buf || !streams[1].buf) {
        fputs("메모리가 부족합니다\n", stderr);
        return 70;
    }

    int child_done = 0, status = 0;
    double child_exit_at = 0;
    int timed_out = 0, cancelled = 0, leftover_term = 0;
    double kill_at = 0;   /* 이 시각에 SIGKILL (0 이면 예정 없음) */
    int kill_sent = 0;
    double kill_sent_at = 0;
    char chunk[8192];

    while (streams[0].fd >= 0 || streams[1].fd >= 0 || !child_done) {
        double t = now_mono();

        /* 1) 취소 신호를 받았다 → 받은 신호(SIGINT/SIGTERM)를 그룹에 그대로 전달 */
        if (g_stop_signal && !cancelled) {
            cancelled = 1;
            signal_group(pid, (int)g_stop_signal);
            kill_at = t + KILL_GRACE;
        }
        /* 2) 시간 초과 */
        if (timeout > 0 && !timed_out && !cancelled && !child_done && t - started >= timeout) {
            timed_out = 1;
            signal_group(pid, SIGTERM);
            kill_at = t + KILL_GRACE;
        }
        /* 3) 자식은 끝났는데 손자가 파이프를 붙잡고 있다 → 정리 */
        if (child_done && !leftover_term && t - child_exit_at > LEFTOVER_WAIT) {
            leftover_term = 1;
            signal_group(pid, SIGTERM);
            if (kill_at == 0)
                kill_at = t + KILL_GRACE;
        }
        /* 4) 유예 시간이 지나도 살아 있으면 SIGKILL */
        if (kill_at > 0 && !kill_sent && t >= kill_at) {
            if (group_alive(pid))
                signal_group(pid, SIGKILL);
            kill_sent = 1;
            kill_sent_at = t;
        }
        /* 5) SIGKILL 뒤에도 파이프가 안 닫히면 더 기다리지 않는다 */
        if (kill_sent && child_done && t - kill_sent_at > 1.0) {
            close_stream(&streams[0]);
            close_stream(&streams[1]);
            break;
        }

        struct pollfd pfd[2];
        nfds_t nfd = 0;
        int which[2];
        for (int i = 0; i < 2; i++) {
            if (streams[i].fd >= 0) {
                pfd[nfd].fd = streams[i].fd;
                pfd[nfd].events = POLLIN;
                pfd[nfd].revents = 0;
                which[nfd] = i;
                nfd++;
            }
        }
        int pr = nfd ? poll(pfd, nfd, 100) : poll(NULL, 0, 100);
        if (pr > 0) {
            for (nfds_t k = 0; k < nfd; k++) {
                if (!(pfd[k].revents & (POLLIN | POLLHUP | POLLERR)))
                    continue;
                stream_t *st = &streams[which[k]];
                ssize_t n = read(st->fd, chunk, sizeof chunk);
                if (n > 0)
                    feed(st, chunk, (size_t)n);
                else if (n == 0 || (errno != EINTR && errno != EAGAIN))
                    close_stream(st); /* EOF */
            }
        }

        if (!child_done) {
            pid_t r = waitpid(pid, &status, WNOHANG);
            if (r == pid) {
                child_done = 1;
                child_exit_at = now_mono();
            }
        }
    }

    /* 출력을 닫은 채 남아 있는 손자 프로세스도 끝낸다. */
    if (group_alive(pid)) {
        signal_group(pid, SIGTERM);
        double until = now_mono() + KILL_GRACE;
        while (group_alive(pid) && now_mono() < until)
            poll(NULL, 0, 50);
        if (group_alive(pid))
            signal_group(pid, SIGKILL);
    }

    free(streams[0].buf);
    free(streams[1].buf);

    int exit_code;
    jbuf_puts(&g_ev, "{\"type\":\"exit\",");
    if (WIFEXITED(status)) {
        exit_code = WEXITSTATUS(status);
        jbuf_printf(&g_ev, "\"code\":%d,\"signal\":null,", exit_code);
    } else if (WIFSIGNALED(status)) {
        exit_code = 128 + WTERMSIG(status);
        jbuf_printf(&g_ev, "\"code\":null,\"signal\":%d,", WTERMSIG(status));
    } else {
        exit_code = 1;
        jbuf_puts(&g_ev, "\"code\":null,\"signal\":null,");
    }
    if (timed_out)
        exit_code = 124;
    jbuf_printf(&g_ev, "\"timed_out\":%s,", timed_out ? "true" : "false");
    if (cancelled)
        jbuf_puts(&g_ev, "\"cancelled\":true,");
    jbuf_printf(&g_ev, "\"duration\":%.3f}", now_mono() - started);
    emit();

    if (g_log)
        fclose(g_log);
    jbuf_free(&g_ev);
    return exit_code;
}
