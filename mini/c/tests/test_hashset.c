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

int main(void)
{
    test_insert_and_find();
    test_duplicate();
    test_grow_many();
    test_fnv1a_known_values();
    if (failures) {
        fprintf(stderr, "hashset 테스트: %d개 실패\n", failures);
        return 1;
    }
    printf("hashset 테스트: 모두 통과\n");
    return 0;
}
