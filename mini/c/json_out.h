/*
 * json_out.h — JSON 한 줄을 만들기 위한 작은 문자열 버퍼.
 *
 * agentrun 과 overlap 이 함께 쓴다. 메모리가 부족하면 메시지를 쓰고
 * 프로그램을 끝낸다(작은 도구이므로 복구보다 단순함을 택했다).
 */
#ifndef JSON_OUT_H
#define JSON_OUT_H

#include <stddef.h>

typedef struct {
    char *data;   /* 항상 '\0' 으로 끝난다 */
    size_t len;   /* '\0' 을 뺀 길이 */
    size_t cap;   /* 할당된 크기 */
} jbuf;

void jbuf_init(jbuf *b);
void jbuf_free(jbuf *b);
void jbuf_reset(jbuf *b);

/* 바이트를 그대로 덧붙인다. */
void jbuf_append(jbuf *b, const char *s, size_t n);
void jbuf_puts(jbuf *b, const char *s);
void jbuf_printf(jbuf *b, const char *fmt, ...)
    __attribute__((format(printf, 2, 3)));

/*
 * s[0..n) 을 JSON 문자열("...")로 덧붙인다.
 * '"', '\\', 제어문자(0x00~0x1F)는 이스케이프하고,
 * 나머지 바이트(UTF-8 포함)는 그대로 통과시킨다.
 */
void jbuf_string(jbuf *b, const char *s, size_t n);

#endif
