/* test_hashset.c — 해시 셋 단위 테스트 */
#include "hashset.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures = 0;

#define CHECK(cond)                                                   \
    do {                                                              \
        if (!(cond)) {                                                \
            fprintf(stderr, "실패 %s:%d: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                               \
        }                                                             \
    } while (0)

static void test_insert_and_find(void)
{
    hashset *s = hs_create();
    CHECK(s != NULL);
    int created = -1;
    hs_entry *a = hs_insert(s, "src/app.py", &created);
    CHECK(a != NULL && created == 1);
    CHECK(hs_find(s, "src/app.py") == a);
    CHECK(hs_find(s, "src/none.py") == NULL);
    CHECK(hs_count(s) == 1);
    hs_destroy(s, NULL);
}

static void test_duplicate(void)
{
    hashset *s = hs_create();
    int created = -1;
    hs_entry *a = hs_insert(s, "같은/경로.txt", &created);
    CHECK(created == 1);
    hs_entry *b = hs_insert(s, "같은/경로.txt", &created);
    CHECK(created == 0);
    CHECK(a == b);
    CHECK(hs_count(s) == 1);
    hs_destroy(s, NULL);
}

static void test_grow_many(void)
{
    enum { N = 20000 };
    hashset *s = hs_create();
    char key[64];
    size_t start_buckets = s->nbuckets;
    for (int i = 0; i < N; i++) {
        snprintf(key, sizeof key, "dir%d/file%d.c", i % 37, i);
        int created = 0;
        hs_entry *e = hs_insert(s, key, &created);
        CHECK(e != NULL && created == 1);
        e->value = malloc(sizeof(int));
        *(int *)e->value = i;
    }
    CHECK(hs_count(s) == N);
    CHECK(s->nbuckets > start_buckets);
    CHECK(s->count * 4 <= s->nbuckets * 3); /* 부하율 3/4 이하 유지 */
    for (int i = 0; i < N; i++) {
        snprintf(key, sizeof key, "dir%d/file%d.c", i % 37, i);
        hs_entry *e = hs_find(s, key);
        CHECK(e != NULL && *(int *)e->value == i);
    }
    /* 넣은 순서가 유지된다 */
    int expect = 0, ordered = 1;
    for (hs_entry *e = s->first; e; e = e->order_next, expect++)
        if (*(int *)e->value != expect)
            ordered = 0;
    CHECK(ordered && expect == N);
    CHECK(hs_find(s, "dir0/file-1.c") == NULL);
    hs_destroy(s, free);
}

static void test_fnv1a_known_values(void)
{
    /* FNV-1a 64비트 공식 테스트 값 */
    CHECK(hs_hash("") == 0xcbf29ce484222325ULL);
    CHECK(hs_hash("a") == 0xaf63dc4c8601ec8cULL);
    CHECK(hs_hash("foobar") == 0x85944171f73967e8ULL);
}

/* 칸 수가 바뀔(재해싱) 때마다 지금까지 넣은 모든 키를 다시 찾을 수 있고 체인이 온전한지 본다. */
static void test_every_rehash_keeps_all_keys(void)
{
    enum { N = 5000 };
    hashset *s = hs_create();
    char key[32];
    size_t buckets = s->nbuckets;
    int rehashes = 0;
    for (int i = 0; i < N; i++) {
        snprintf(key, sizeof key, "k%d", i);
        CHECK(hs_insert(s, key, NULL) != NULL);
        if (s->nbuckets != buckets) {
            CHECK(s->nbuckets == buckets * 2);
            buckets = s->nbuckets;
            rehashes++;
            int ok = 1;
            for (int j = 0; j <= i; j++) {
                snprintf(key, sizeof key, "k%d", j);
                hs_entry *e = hs_find(s, key);
                if (!e || strcmp(e->key, key) != 0)
                    ok = 0;
            }
            CHECK(ok);
            /* 모든 칸의 체인 길이 합 == 항목 수, 각 항목은 자기 칸에 있다 */
            size_t total = 0;
            for (size_t b = 0; b < s->nbuckets; b++)
                for (hs_entry *e = s->buckets[b]; e; e = e->next, total++)
                    if (hs_hash(e->key) % s->nbuckets != b)
                        ok = 0;
            CHECK(ok && total == s->count);
        }
    }
    CHECK(rehashes >= 8); /* 16 → 8192 칸 */
    hs_destroy(s, NULL);
}

static int freed_values = 0;
static void count_free(void *p)
{
    freed_values++;
    free(p);
}

static void test_destroy_frees_every_value_once(void)
{
    hashset *s = hs_create();
    char key[32];
    for (int i = 0; i < 1000; i++) {
        snprintf(key, sizeof key, "v%d", i % 500); /* 절반은 중복 */
        int created = 0;
        hs_entry *e = hs_insert(s, key, &created);
        if (created)
            e->value = malloc(1);
    }
    CHECK(hs_count(s) == 500);
    freed_values = 0;
    hs_destroy(s, count_free);
    CHECK(freed_values == 500);
}

static void test_empty_and_null(void)
{
    hashset *s = hs_create();
    CHECK(hs_count(s) == 0);
    CHECK(hs_find(s, "") == NULL);
    CHECK(s->first == NULL && s->last == NULL);
    hs_destroy(s, count_free); /* 빈 셋: free_value 가 불리지 않는다 */
    hs_destroy(NULL, NULL);    /* NULL 도 안전하다 */
}

static void test_empty_string_and_similar_keys(void)
{
    hashset *s = hs_create();
    hs_entry *a = hs_insert(s, "", NULL);
    hs_entry *b = hs_insert(s, "a", NULL);
    hs_entry *c = hs_insert(s, "a/", NULL);
    CHECK(a && b && c && a != b && b != c);
    CHECK(hs_find(s, "") == a && hs_find(s, "a") == b && hs_find(s, "a/") == c);
    CHECK(hs_count(s) == 3);
    hs_destroy(s, NULL);
}

int main(void)
{
    test_insert_and_find();
    test_duplicate();
    test_grow_many();
    test_fnv1a_known_values();
    test_every_rehash_keeps_all_keys();
    test_destroy_frees_every_value_once();
    test_empty_and_null();
    test_empty_string_and_similar_keys();
    if (failures) {
        fprintf(stderr, "hashset 테스트: %d개 실패\n", failures);
        return 1;
    }
    printf("hashset 테스트: 모두 통과\n");
    return 0;
}
