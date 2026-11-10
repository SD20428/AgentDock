# AgentDock Mini 빌드
#   make        C 프로그램(bin/agentrun, bin/overlap) 빌드
#   make test   C 단위 테스트 + agentrun/overlap 통합 테스트 + Python 테스트
#   make clean  빌드 결과 삭제

CC      = gcc
CFLAGS  = -std=c11 -Wall -Wextra -O2 -D_POSIX_C_SOURCE=200809L
PYTHON ?= python3
BIN     = bin

all: $(BIN)/agentrun $(BIN)/overlap

$(BIN):
	mkdir -p $(BIN)

$(BIN)/agentrun: c/agentrun.c c/json_out.c c/json_out.h | $(BIN)
	$(CC) $(CFLAGS) -o $@ c/agentrun.c c/json_out.c

$(BIN)/overlap: c/overlap.c c/hashset.c c/hashset.h c/json_out.c c/json_out.h | $(BIN)
	$(CC) $(CFLAGS) -o $@ c/overlap.c c/hashset.c c/json_out.c

$(BIN)/test_hashset: c/tests/test_hashset.c c/hashset.c c/hashset.h | $(BIN)
	$(CC) $(CFLAGS) -Ic -o $@ c/tests/test_hashset.c c/hashset.c

test: all $(BIN)/test_hashset
	@echo "== C 단위 테스트 (hashset) =="
	./$(BIN)/test_hashset
	@echo "== C 통합 테스트 (agentrun, overlap) =="
	$(PYTHON) -m unittest discover -s c/tests -p 'test_*.py'
	@echo "== valgrind 누수 검사 (설치돼 있을 때만) =="
	sh c/tests/valgrind_check.sh
	@echo "== Python 테스트 =="
	$(PYTHON) -m unittest discover -s tests

clean:
	rm -rf $(BIN)

.PHONY: all test clean
