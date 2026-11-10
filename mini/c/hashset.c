/* hashset.c — FNV-1a + 체이닝 + 재해싱 해시 셋 구현 */
#include "hashset.h"

#include <stdlib.h>
#include <string.h>

#define INITIAL_BUCKETS 16

uint64_t hs_hash(const char *key)
{
    /* FNV-1a: 바이트마다 XOR 한 뒤 FNV 소수를 곱한다. */
    uint64_t h = 14695981039346656037ULL;  /* offset basis */
    for (const unsigned char *p = (const unsigned char *)key; *p; p++) {
        h ^= *p;
        h *= 1099511628211ULL;            /* FNV prime */
    }
    return h;
}

hashset *hs_create(void)
{
    hashset *s = calloc(1, sizeof *s);
    if (!s)
        return NULL;
    s->buckets = calloc(INITIAL_BUCKETS, sizeof *s->buckets);
    if (!s->buckets) {
        free(s);
        return NULL;
    }
    s->nbuckets = INITIAL_BUCKETS;
    return s;
}

void hs_destroy(hashset *s, void (*free_value)(void *))
{
    if (!s)
        return;
    hs_entry *e = s->first;
    while (e) {
        hs_entry *next = e->order_next;
        if (free_value)
            free_value(e->value);
        free(e->key);
        free(e);
        e = next;
    }
    free(s->buckets);
    free(s);
}

hs_entry *hs_find(const hashset *s, const char *key)
{
    size_t i = (size_t)(hs_hash(key) % s->nbuckets);
    for (hs_entry *e = s->buckets[i]; e; e = e->next)
        if (strcmp(e->key, key) == 0)
            return e;
    return NULL;
}

/* 칸 수를 두 배로 늘리고 모든 항목을 새 칸에 다시 넣는다(재해싱). */
static int grow(hashset *s)
{
    size_t n = s->nbuckets * 2;
    hs_entry **b = calloc(n, sizeof *b);
    if (!b)
        return -1;
    for (hs_entry *e = s->first; e; e = e->order_next) {
        size_t i = (size_t)(hs_hash(e->key) % n);
        e->next = b[i];
        b[i] = e;
    }
    free(s->buckets);
    s->buckets = b;
    s->nbuckets = n;
    return 0;
}

hs_entry *hs_insert(hashset *s, const char *key, int *created)
{
    hs_entry *found = hs_find(s, key);
    if (found) {
        if (created)
            *created = 0;
        return found;
    }
    /* 넣은 뒤 항목 수가 칸 수의 3/4 를 넘으면 먼저 늘린다. */
    if ((s->count + 1) * 4 > s->nbuckets * 3 && grow(s) != 0)
        return NULL;

    hs_entry *e = calloc(1, sizeof *e);
    if (!e)
        return NULL;
    size_t len = strlen(key);
    e->key = malloc(len + 1);
    if (!e->key) {
        free(e);
        return NULL;
    }
    memcpy(e->key, key, len + 1);

    size_t i = (size_t)(hs_hash(key) % s->nbuckets);
    e->next = s->buckets[i];
    s->buckets[i] = e;

    if (s->last)
        s->last->order_next = e;
    else
        s->first = e;
    s->last = e;
    s->count++;
    if (created)
        *created = 1;
    return e;
}

size_t hs_count(const hashset *s)
{
    return s->count;
}
