/*
 * hashset.h — 직접 구현한 문자열 해시 셋.
 *
 *  - 해시 함수: FNV-1a (64비트)
 *  - 충돌 처리: 체이닝(같은 칸의 항목을 연결 리스트로 잇는다)
 *  - 자동 확장: 항목 수가 칸 수의 3/4 를 넘으면 칸을 두 배로 늘리고 다시 배치(재해싱)
 *
 * 각 항목에는 value 포인터를 하나 붙일 수 있어서 "키 → 값" 맵처럼도 쓸 수 있다.
 * 항목은 넣은 순서대로도 이어져 있어서(order_next) 출력 순서가 항상 같다.
 */
#ifndef HASHSET_H
#define HASHSET_H

#include <stddef.h>
#include <stdint.h>

typedef struct hs_entry {
    char *key;                   /* 복사해서 보관하는 키 */
    void *value;                 /* 사용자가 붙이는 값 (없으면 NULL) */
    struct hs_entry *next;       /* 같은 칸의 다음 항목 (체이닝) */
    struct hs_entry *order_next; /* 넣은 순서상 다음 항목 */
} hs_entry;

typedef struct {
    hs_entry **buckets;
    size_t nbuckets;
    size_t count;
    hs_entry *first; /* 넣은 순서의 처음 */
    hs_entry *last;  /* 넣은 순서의 끝 */
} hashset;

uint64_t hs_hash(const char *key);

/* 빈 셋을 만든다. 실패하면 NULL. */
hashset *hs_create(void);

/* 셋을 모두 해제한다. free_value 가 NULL 이 아니면 각 value 에 호출한다. */
void hs_destroy(hashset *s, void (*free_value)(void *));

/* key 가 있으면 그 항목, 없으면 NULL. */
hs_entry *hs_find(const hashset *s, const char *key);

/*
 * key 를 넣는다. 이미 있으면 기존 항목을 돌려주고 *created = 0,
 * 새로 넣었으면 *created = 1. 메모리 부족이면 NULL.
 * created 는 NULL 이어도 된다.
 */
hs_entry *hs_insert(hashset *s, const char *key, int *created);

size_t hs_count(const hashset *s);

#endif
