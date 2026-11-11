# AgentDock Mini 빌드
#   make        C 프로그램(bin/agentrun, bin/overlap) 빌드
#   make test   C 단위 테스트 + agentrun/overlap 통합 테스트 + Python 테스트
#   make clean  빌드 결과 삭제
#   make sanitize  ASan/UBSan 으로 bin/san/ 에 따로 빌드해 C 테스트 실행(valgrind 대체)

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

# ---- ASan/UBSan 빌드 (valgrind 대체). 기존 all/test 와 별도로 bin/san/ 에 만든다. ----
SAN      = $(BIN)/san
SANFLAGS = -std=c11 -Wall -Wextra -D_POSIX_C_SOURCE=200809L -fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer -g -O1
SAN_ENV  = ASAN_OPTIONS=detect_leaks=1:abort_on_error=0:exitcode=99 UBSAN_OPTIONS=print_stacktrace=1:halt_on_error=1:exitcode=98

$(SAN):
	mkdir -p $(SAN)

$(SAN)/agentrun: c/agentrun.c c/json_out.c c/json_out.h | $(SAN)
	$(CC) $(SANFLAGS) -o $@ c/agentrun.c c/json_out.c

$(SAN)/overlap: c/overlap.c c/hashset.c c/hashset.h c/json_out.c c/json_out.h | $(SAN)
	$(CC) $(SANFLAGS) -o $@ c/overlap.c c/hashset.c c/json_out.c

$(SAN)/test_hashset: c/tests/test_hashset.c c/hashset.c c/hashset.h | $(SAN)
	$(CC) $(SANFLAGS) -Ic -o $@ c/tests/test_hashset.c c/hashset.c

sanitize: $(SAN)/agentrun $(SAN)/overlap $(SAN)/test_hashset
	@echo "== C 단위 테스트 (hashset, ASan/UBSan) =="
	$(SAN_ENV) ./$(SAN)/test_hashset
	@echo "== C 통합 테스트 (agentrun, overlap, ASan/UBSan) =="
	$(SAN_ENV) AGENTRUN_BIN_DIR=$(SAN) AGENTRUN_SANITIZE=1 $(PYTHON) -m unittest discover -s c/tests -p 'test_*.py'

.PHONY: all test clean sanitize
