/* json_out.c — JSON 문자열 버퍼 구현 */
#include "json_out.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void die_oom(void)
{
    fputs("메모리가 부족합니다\n", stderr);
    exit(70);
}

/* 최소 need 바이트(+ '\0')가 더 들어가도록 버퍼를 늘린다. */
static void reserve(jbuf *b, size_t need)
{
    if (b->len + need + 1 <= b->cap)
        return;
    size_t cap = b->cap ? b->cap : 256;
    while (cap < b->len + need + 1)
        cap *= 2;
    char *p = realloc(b->data, cap);
    if (!p)
        die_oom();
    b->data = p;
    b->cap = cap;
}

void jbuf_init(jbuf *b)
{
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
    reserve(b, 0);
    b->data[0] = '\0';
}

void jbuf_free(jbuf *b)
{
    free(b->data);
    b->data = NULL;
    b->len = b->cap = 0;
}

void jbuf_reset(jbuf *b)
{
    b->len = 0;
    b->data[0] = '\0';
}

void jbuf_append(jbuf *b, const char *s, size_t n)
{
    reserve(b, n);
    memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = '\0';
}

void jbuf_puts(jbuf *b, const char *s)
{
    jbuf_append(b, s, strlen(s));
}

void jbuf_printf(jbuf *b, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (n < 0)
        return;
    reserve(b, (size_t)n);
    va_start(ap, fmt);
    vsnprintf(b->data + b->len, (size_t)n + 1, fmt, ap);
    va_end(ap);
    b->len += (size_t)n;
}

void jbuf_string(jbuf *b, const char *s, size_t n)
{
    static const char hex[] = "0123456789abcdef";
    jbuf_append(b, "\"", 1);
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        switch (c) {
        case '"':  jbuf_append(b, "\\\"", 2); break;
        case '\\': jbuf_append(b, "\\\\", 2); break;
        case '\n': jbuf_append(b, "\\n", 2); break;
        case '\r': jbuf_append(b, "\\r", 2); break;
        case '\t': jbuf_append(b, "\\t", 2); break;
        case '\b': jbuf_append(b, "\\b", 2); break;
        case '\f': jbuf_append(b, "\\f", 2); break;
        default:
            if (c < 0x20) {
                char esc[6] = {'\\', 'u', '0', '0', hex[c >> 4], hex[c & 0xF]};
                jbuf_append(b, esc, 6);
            } else {
                /* 일반 문자와 UTF-8 바이트는 그대로 */
                jbuf_append(b, (const char *)&s[i], 1);
            }
        }
    }
    jbuf_append(b, "\"", 1);
}
