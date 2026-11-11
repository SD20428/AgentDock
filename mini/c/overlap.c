/*
 * overlap — 작업들이 바꾼 파일 목록에서 "같은 파일을 둘 이상의 작업이 바꿨는지" 찾는다.
 *
 * 입력(표준 입력):
 *   @task t1
 *   src/app.py
 *   README.md
 *   @task t3
 *   src/app.py
 *
 * 출력(JSON Lines):
 *   {"path":"src/app.py","tasks":["t1","t3"]}
 *   {"type":"summary","files":2,"conflicts":1}
 *
 * 해시 셋의 각 항목(파일 경로)에 "그 파일을 바꾼 작업 번호 목록"을 붙여 둔다.
 * 같은 작업 ID가 입력에 여러 번 나오면 하나의 작업으로 합친다(작업 ID → 번호도 해시 셋으로 찾는다).
 */
#define _POSIX_C_SOURCE 200809L

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hashset.h"
#include "json_out.h"

/* 작업 번호(task_ids 의 위치) 목록 */
typedef struct {
    size_t *items;
    size_t n, cap;
} idx_list;

static void die_oom(void)
{
    fputs("메모리가 부족합니다\n", stderr);
    exit(70);
}

static void idx_push(idx_list *l, size_t v)
{
    if (l->n == l->cap) {
        size_t cap = l->cap ? l->cap * 2 : 4;
        size_t *p = realloc(l->items, cap * sizeof *p);
        if (!p)
            die_oom();
        l->items = p;
        l->cap = cap;
    }
    l->items[l->n++] = v;
}

/* 목록에 v 가 이미 있으면 1 */
static int idx_has(const idx_list *l, size_t v)
{
    for (size_t i = l->n; i > 0; i--) /* 방금 넣은 작업일 가능성이 가장 크므로 뒤에서부터 */
        if (l->items[i - 1] == v)
            return 1;
    return 0;
}

static void idx_free(void *p)
{
    idx_list *l = p;
    if (l) {
        free(l->items);
        free(l);
    }
}

/* 앞뒤 공백과 줄바꿈을 지운다. */
static char *trim(char *s)
{
    while (*s == ' ' || *s == '\t')
        s++;
    size_t n = strlen(s);
    while (n > 0 && (s[n - 1] == '\n' || s[n - 1] == '\r' || s[n - 1] == ' ' || s[n - 1] == '\t'))
        s[--n] = '\0';
    return s;
}

int main(void)
{
    hashset *set = hs_create();   /* 파일 경로 → idx_list* */
    hashset *tasks = hs_create(); /* 작업 ID → size_t* (task_ids 의 위치) */
    if (!set || !tasks)
        die_oom();

    /* task_ids[i] 는 tasks 셋 항목의 키를 빌려 쓴다(따로 해제하지 않는다). */
    const char **task_ids = NULL;
    size_t ntasks = 0, task_cap = 0;
    long current = -1; /* 지금 읽는 작업의 번호 */

    char *line = NULL;
    size_t line_cap = 0;
    while (getline(&line, &line_cap, stdin) != -1) {
        char *s = trim(line);
        if (*s == '\0')
            continue;

        if (strncmp(s, "@task", 5) == 0 && (s[5] == ' ' || s[5] == '\t' || s[5] == '\0')) {
            char *id = trim(s + 5);
            if (*id == '\0') {
                fputs("경고: 작업 ID가 없는 @task 줄을 무시합니다\n", stderr);
                current = -1;
                continue;
            }
            int created = 0;
            hs_entry *te = hs_insert(tasks, id, &created);
            if (!te)
                die_oom();
            if (created) {
                if (ntasks == task_cap) {
                    task_cap = task_cap ? task_cap * 2 : 8;
                    const char **p = realloc(task_ids, task_cap * sizeof *p);
                    if (!p)
                        die_oom();
                    task_ids = p;
                }
                size_t *idx = malloc(sizeof *idx);
                if (!idx)
                    die_oom();
                *idx = ntasks;
                te->value = idx;
                task_ids[ntasks++] = te->key;
            }
            current = (long)*(size_t *)te->value;
            continue;
        }

        if (current < 0) {
            fprintf(stderr, "경고: @task 줄보다 먼저 나온 경로를 무시합니다: %s\n", s);
            continue;
        }

        int created = 0;
        hs_entry *e = hs_insert(set, s, &created);
        if (!e)
            die_oom();
        if (created) {
            e->value = calloc(1, sizeof(idx_list));
            if (!e->value)
                die_oom();
        }
        idx_list *l = e->value;
        /* 같은 작업(같은 ID가 다시 나온 경우 포함)이 같은 경로를 여러 번 내도 한 번만 센다 */
        if (!idx_has(l, (size_t)current))
            idx_push(l, (size_t)current);
    }
    free(line);

    jbuf out;
    jbuf_init(&out);
    size_t conflicts = 0;
    for (hs_entry *e = set->first; e; e = e->order_next) {
        idx_list *l = e->value;
        if (l->n < 2)
            continue;
        conflicts++;
        jbuf_puts(&out, "{\"path\":");
        jbuf_string(&out, e->key, strlen(e->key));
        jbuf_puts(&out, ",\"tasks\":[");
        for (size_t i = 0; i < l->n; i++) {
            if (i)
                jbuf_puts(&out, ",");
            const char *id = task_ids[l->items[i]];
            jbuf_string(&out, id, strlen(id));
        }
        jbuf_puts(&out, "]}\n");
        fwrite(out.data, 1, out.len, stdout);
        jbuf_reset(&out);
    }
    printf("{\"type\":\"summary\",\"files\":%zu,\"conflicts\":%zu}\n", hs_count(set), conflicts);

    jbuf_free(&out);
    hs_destroy(set, idx_free);
    free(task_ids);
    hs_destroy(tasks, free);
    return 0;
}
