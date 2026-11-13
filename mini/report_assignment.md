# AgentDock Mini 사용자 정의 함수 보고서 (과제 제출용)

## 0. 개요

이 프로그램은 **여러 AI가 같은 작업물(프로젝트 폴더)을 동시에 고칠 때 생기는 충돌을 막는 도구**다.
사용자가 큰 작업을 입력하면 관리 AI가 이를 하위 작업으로 나누고, AI마다 따로 떨어진 작업 폴더를 주어 동시에 실행한다.
작업이 끝나면 결과를 검토해 하나씩 합치고, 합칠 때 충돌이 나면 충돌 부분만 AI에게 맡긴다.
AI가 해결하지 못하면 원래 상태로 되돌린 뒤 사용자에게 알린다. 아래는 report.md 1장의 흐름도를 줄인 것이다.

```
사용자 ──"전체 작업"──▶ run_goal (pipeline.py)
   ① ensure_repo ──────── Git 저장소가 아니면 init + 첫 커밋
   ② plan_tasks ───────── 관리 AI가 하위 작업 N개로 나눔
      create_worktree ─── 작업마다 브랜치 mini/t<ID>-<제목>, 폴더 <프로젝트>.worktrees/t<ID>
   ③ claim_task → _run_task → C agentrun ── 병렬 실행, 출력 감시, 시간 초과 시 그룹 종료
   ④ merge_run ────────── 모두 검토한 뒤 승인된 작업만 순서대로 병합
   ⑤ merge_with_resolver ─ 충돌 → resolve_conflict(충돌 블록만) / 해결 불가 → 되돌리고 사용자 알림
   ⑥ cleanup_task ─────── worktree와 브랜치 정리
```

이 보고서에서는 단계마다 핵심 함수를 1~3개 골라 모두 10개를 싣는다. 코드는 실제 파일에서 그대로 복사했고,
80줄을 넘는 함수(`agentrun.c`의 `main`)만 핵심 부분을 남기고 `(중략: …)` 줄로 빠진 곳을 표시했다.

---

## 1. ① 저장소 준비

### `ensure_repo(path, allow_init=True)` — `agentdock_mini/gitops.py`

**코드**

```python
def ensure_repo(path, allow_init=True):
    """프로젝트 폴더를 Git 저장소로 준비한다. (기준 브랜치, 새로 만들었는지)를 돌려준다.

    기본은 자동: Git 저장소가 아니면 git init -b main, 커밋이 없으면 현재 상태로 첫 커밋을 만든다.
    allow_init=False(CLI --no-init)이면 자동으로 만들지 않고 거부한다.
    다른 저장소의 하위 폴더이거나 비밀 정보일 수 있는 파일이 있으면 언제나 거부한다.
    """
    path = Path(path).resolve()
    if not path.is_dir():
        raise GitError(f"폴더가 없습니다: {path}")

    root = repo_root(path)
    if root is not None and root != path:
        raise GitError(f"이 폴더는 다른 Git 저장소({root})의 하위 폴더입니다. 저장소 최상위 폴더를 등록하세요.")

    created = False
    if root is None:
        if not allow_init:
            raise GitError("Git 저장소가 아닙니다. 자동으로 만들려면 --no-init 을 빼고 다시 실행하세요.")
        git(["init", "-q", "-b", "main"], path)
        created = True

    if not has_commit(path):
        if not allow_init:
            raise GitError("커밋이 하나도 없는 저장소입니다. 첫 커밋을 자동으로 만들려면 --no-init 을 빼세요.")
        make_initial_commit(path)  # 비밀 파일이 있으면 GitError (staging 은 되돌려 둔다)
        created = True

    return current_branch(path), created
```

**설계 과정**
- 문제: 작업 폴더를 나눠 주는 Git(파일 변경 기록을 저장하는 프로그램)의 worktree 기능은 커밋(파일 상태를 저장한 기록)이 있어야 쓸 수 있다. 그런데 사용자 폴더는 Git 저장소가 아닐 수 있다.
- 선택지: 사용자에게 `git init`을 시키는 방법과 자동으로 만드는 방법을 검토했다.
- 선택: 바로 쓸 수 있게 자동 생성을 기본으로 하고, `allow_init=False`로 끌 수 있게 했다. 다른 저장소의 하위 폴더는 기록이 섞이므로 거부한다. 첫 커밋(`make_initial_commit`)은 `.env` 같은 비밀 파일이 있으면 만들지 않는다.

**핵심 기능** (주석 참고)
1. 폴더와 상위 저장소를 확인한다.
2. 저장소가 아니면 `git init -b main`, 커밋이 없으면 첫 커밋을 만든다.
3. `(기준 브랜치, 새로 만들었는지)`를 돌려준다.

---

## 2. ② 작업 분할과 브랜치·worktree 배정

### `plan_tasks(goal: str, project_path: str, manager: str = "mock", worker_agent: str = "mock", max_tasks: int = 5) -> list` — `agentdock_mini/manager.py`

**코드**

```python
def plan_tasks(goal: str, project_path: str, manager: str = "mock",
               worker_agent: str = "mock", max_tasks: int = 5) -> list:
    """전체 작업(goal)을 하위 작업으로 나눈다.

    반환: [{"title": str, "input": str, "agent": str}, ...]  (1개 이상, max_tasks 이하)
    실패하면 ManagerError.
    """
    _check_manager(manager)
    if worker_agent not in AGENTS:
        raise ManagerError(f"알 수 없는 작업자 에이전트: {worker_agent} (가능: {', '.join(AGENTS)})")
    if not isinstance(goal, str) or not goal.strip():
        raise ManagerError("전체 작업 내용이 비어 있습니다")
    if not isinstance(max_tasks, int) or max_tasks < 1:
        raise ManagerError("max_tasks 는 1 이상이어야 합니다")

    files, count = _project_files(project_path)
    data = {"request": "plan", "goal": goal.strip(), "max_tasks": max_tasks,
            "worker_agent": worker_agent, "file_count": count, "files": files}
    prompt = _fill(PLAN_PROMPT, data, max_tasks=max_tasks, agents="|".join(_allowed_agents(worker_agent)),
                   worker_agent=worker_agent, file_limit=FILE_LIST_LIMIT)
    tasks = _ask_json(manager, prompt, project_path,
                      lambda d: _clean_plan(d, worker_agent, max_tasks))
    if not tasks:
        raise ManagerError("관리 AI가 유효한 하위 작업을 하나도 만들지 못했습니다")
    return tasks
```

**설계 과정**
- 문제: 두 AI가 같은 파일을 고치면 합칠 때 충돌한다. AI의 답은 모양이 매번 달라 그대로 읽기 어렵다.
- 선택지: 사람이 나누기, AI에게 자유 글로 받기, JSON(정해진 데이터 형식)으로 받기를 비교했다.
- 선택: 파일 목록을 보여 주고 "서로 다른 파일을 고치게 나누라"는 규칙을 준다. 답은 JSON으로 받아 `_clean_plan`이 빈 값·중복·개수 초과를 거른다. 형식이 틀리면 한 번 더 묻는다. 다만 규칙은 부탁일 뿐이라 AI가 어길 수 있어서 뒤의 충돌 해결이 필요하다.

**핵심 기능**
1. 입력 값을 검사하고 파일 목록(최대 200개)을 구한다.
2. 프롬프트를 채워 묻고 `_clean_plan`으로 검증한다.
3. 남은 작업이 없으면 `ManagerError`를 낸다.

### `create_worktree(project_path, base_branch, task_id, title)` — `agentdock_mini/gitops.py`

**코드** (위치를 정하는 보조 함수 `worktree_location` 포함)

```python
def worktree_location(project_path, task_id) -> Path:
    """<상위폴더>/<프로젝트폴더이름>.worktrees/t<ID> — 원본 폴더 밖에 만든다."""
    project_path = Path(project_path).resolve()
    return project_path.parent / f"{project_path.name}.worktrees" / f"t{task_id}"


def create_worktree(project_path, base_branch, task_id, title):
    branch = f"mini/t{task_id}-{slugify(title)}"
    wt = worktree_location(project_path, task_id)
    if wt.exists():
        raise GitError(f"worktree 폴더가 이미 있습니다: {wt}")
    wt.parent.mkdir(parents=True, exist_ok=True)
    git(["worktree", "add", "-q", "-b", branch, str(wt), base_branch], project_path)
    return branch, wt
```

**설계 과정**
- 문제: 여러 AI가 한 폴더에서 일하면 같은 파일을 서로 덮어쓴다.
- 선택지: 폴더 복사, 브랜치(작업 기록의 갈래)만 나누기, worktree(한 저장소에서 작업 폴더를 여럿 꺼내 쓰는 기능)를 비교했다.
- 선택: 복사본은 합치기 어렵고, 브랜치만으로는 폴더가 하나다. worktree는 폴더는 따로, 기록은 공유라 병합(변경 합치기)이 쉽다. 폴더는 원본 **밖**에 둔다. 안에 두면 원본 Git이 작업 폴더를 새 파일로 인식해 섞일 수 있다.

**핵심 기능**
1. 브랜치 이름 `mini/t<ID>-<제목>`과 폴더 위치를 정한다.
2. 폴더가 이미 있으면 덮어쓰지 않고 거부한다.
3. `git worktree add -b`로 만든다. 동시 호출은 `_run_task`의 `_git_lock`이 막는다.

---

## 3. ③ 병렬 실행과 터미널 감시

### `Database.claim_task(self, task_id) -> bool` — `agentdock_mini/db.py`

**코드**

```python
    def claim_task(self, task_id) -> bool:
        """대기 중인 작업을 '실행 중'으로 바꾼다. 다른 곳에서 먼저 가져갔으면 False."""
        cur = self._exec(
            "UPDATE tasks SET status = 'running', started_at = ?, reason = NULL"
            " WHERE id = ? AND status = 'queued'", (time.time(), int(task_id)))
        return cur.rowcount == 1
```

**설계 과정**
- 문제: 여러 스레드(동시에 도는 실행 흐름)나 다른 터미널의 프로그램이 같은 대기 작업을 동시에 꺼내면 두 번 실행될 수 있다.
- 선택지: ① 읽고(SELECT) 나서 바꾸기(UPDATE)는 두 문장 사이에 다른 쪽이 끼어들 수 있다. ② 파이썬 잠금은 다른 프로그램을 막지 못한다. ③ SQL 한 문장에 조건 넣기.
- 선택: ③. 검사와 변경이 한 문장이라 데이터베이스가 원자적으로(끼어들 틈 없이 한 번에) 처리한다. 둘이 동시에 실행해도 한쪽만 행을 바꾼다.

**핵심 기능** (주석 참고)
1. `queued`인 행만 `running`으로 바꾼다.
2. 바뀐 행이 1개면 `True`, 0개면 이미 누가 가져갔으므로 `False`다.
3. `run_queued`는 `False`인 작업을 건너뛴다.

### `Scheduler._run_task(self, task_id)` — `agentdock_mini/scheduler.py`

**코드**

```python
    def _run_task(self, task_id):
        task = self.db.get_task(task_id)
        project = self.db.get_project(task["project_id"])
        label = task_label(task_id)
        self._emit("status", task_id, "running")

        try:
            cmd = build_command(task["agent"], task["prompt_or_command"])
        except RunnerError as e:
            self._log(task_id, "system", str(e))
            self._finish(task_id, "failed", reason=str(e))
            return

        with self._git_lock:
            branch, wt = gitops.create_worktree(project["path"], project["base_branch"],
                                                task_id, task["title"])
        self.db.update_task(task_id, branch=branch, worktree_path=str(wt))
        self._log(task_id, "system", f"worktree 준비: {wt} (브랜치 {branch})")

        if self._cancel_requested(task_id):
            self._end_cancelled(task, project, wt)
            return

        log_dir = home_dir() / "logs"
        log_dir.mkdir(exist_ok=True)

        def on_start(proc):
            self.db.update_task(task_id, pid=proc.pid)
            if self._cancel_requested(task_id):  # PID 저장 직전에 취소가 들어온 경우
                proc.send_signal(signal.SIGTERM)

        def on_event(ev):
            kind = ev.get("type")
            if kind == "out":
                self._log(task_id, ev["stream"], ev["line"], ev.get("ts"))
            elif kind == "start":
                self._log(task_id, "system", f"실행 시작 (pid {ev['pid']}): {' '.join(cmd)}")
            elif kind == "error":
                self._log(task_id, "system", f"실행 실패: {ev['message']}")

        result = run_agentrun(cmd, wt, task["timeout"], log_dir / f"{label}.jsonl",
                              child_env(label), on_event, on_start)
        self.db.update_task(task_id, pid=None)
        code = result.get("code")

        if result.get("cancelled") or self._cancel_requested(task_id):
            self._end_cancelled(task, project, wt, code)
            return

        if result.get("timed_out"):
            status, reason = "failed", f"시간 초과({task['timeout']:g}초)"
        elif result.get("error"):
            status, reason = "failed", result["error"]
        elif code == 0:
            status, reason = "done", None
        elif code is None:
            status, reason = "failed", f"신호 {result.get('signal')}(으)로 종료"
        else:
            status, reason = "failed", f"종료 코드 {code}"

        suffix = "" if status == "done" else " (실패)"
        self._commit(task_id, wt, f"mini: {task['title']}{suffix}")
        self._log(task_id, "system", "완료" if status == "done" else f"실패: {reason}")
        self._finish(task_id, status, exit_code=code, reason=reason)
```

**설계 과정**
- 문제: 작업 하나에 폴더 만들기, 실행, 판정, 저장이 다 필요하고 실패 원인도 여러 가지다.
- 선택지: 단계마다 다른 함수가 상태를 바꾸게 하기와 한 함수가 전 과정을 맡기를 비교했다.
- 선택: 스레드 하나가 작업 하나를 이 함수로 끝까지 처리한다. 상태 변화를 한곳에서 볼 수 있다. 결과는 실패해도 **작업 브랜치에만** 커밋하므로 원본은 안전하다. 취소되면 하던 변경을 커밋해 두고 폴더를 정리한다.

**핵심 기능**
1. 명령을 만들고, 잠금 안에서 worktree를 만든다.
2. `run_agentrun`으로 그 폴더에서 AI를 실행하며 출력을 기록한다.
3. 시간 초과·오류·종료 코드·신호로 `done`/`failed`/`cancelled`를 정한다.
4. 변경을 작업 브랜치에 커밋한다.

### `signal_group(pid_t pgid, int sig)`와 `main(int argc, char **argv)` — `c/agentrun.c`

**코드** — 프로세스 그룹 함수

```c
static void signal_group(pid_t pgid, int sig)
{
    kill(-pgid, sig); /* 그룹이 이미 없으면(ESRCH) 무시한다 */
}

static int group_alive(pid_t pgid)
{
    return kill(-pgid, 0) == 0;
}
```

**코드** — `main` (237줄이라 핵심 부분만 싣는다)

```c
int main(int argc, char **argv)
{
    /* ... (중략: 명령줄 인자 해석, 로그 파일 열기, 취소 신호 처리기 등록, stdout·stderr·실행 결과 보고용 파이프 3개 만들기) */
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
    /* ... (중략: 부모 쪽 파이프 정리, exec 성공 여부 확인, start 이벤트 출력, 줄 버퍼와 상태 변수 준비) */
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
        /* ... (중략: 5) SIGKILL 뒤에도 파이프가 안 닫히면 반복을 끝냄, 감시할 파이프 목록 pfd 만들기) */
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
    /* ... (중략: 남은 손자 프로세스 정리, 종료 코드·신호·시간 초과 여부를 담은 exit 이벤트 출력) */
    return exit_code;
}
```

**설계 과정**
- 문제: AI 프로그램은 다른 프로그램(손자 프로세스)을 또 띄운다. 본체만 끄면 손자가 남아 파일을 계속 고칠 수 있다.
- 선택지: 본체 PID에만 신호(프로세스에 보내는 알림)를 보내기와 프로세스 그룹(신호를 함께 받는 묶음)에 보내기를 비교했다.
- 선택: 자식을 `setpgid`로 새 그룹 대표로 만들고 `kill(-pgid, sig)`로 그룹 전체에 보낸다. stdout·stderr는 `poll`로 동시에 지켜봐 한쪽을 기다리다 멈추지 않게 했다.

**핵심 기능**
1. `fork` 후 자식이 새 그룹을 만들고 `execvp`로 AI를 실행한다(쉘 없이).
2. 취소면 받은 신호를, 시간 초과면 `SIGTERM`을 그룹에 보낸다.
3. 3초 뒤에도 살아 있으면 `SIGKILL`을 보낸다.
4. 읽은 출력을 줄 단위 JSON으로 내보낸다.

---

## 4. ④ 변경 검토와 순차 병합

### `merge_run(db, run_id, manager="mock", on_event=None, mgr=None) -> str` — `agentdock_mini/pipeline.py`

**코드**

```python
def merge_run(db, run_id, manager="mock", on_event=None, mgr=None) -> str:
    """끝난 하위 작업들을 검토하고 merge_order 순서대로 병합·정리한다. run 의 최종 상태를 돌려준다."""
    emit = _emitter(on_event)
    mgr = mgr or _load_manager()
    run = db.get_run(run_id)
    project = db.get_project(run["project_id"])
    path, base = project["path"], project["base_branch"]

    # 4. 검토 (병합 전에 모두 검토하므로 관리 AI 오류가 나도 원본은 아직 그대로다)
    db.update_run(run_id, status="reviewing")
    approved = []
    for task in db.list_tasks(run_id=run_id):
        if task["status"] != "done":  # 실패·취소: 건너뛰고 worktree 만 정리(브랜치는 남김)
            db.update_task(task["id"], merge_note=f"건너뜀({task['status']})")
            cleanup(db, task["id"], merged=False)
            continue
        diff = gitops.diff_text(path, base, task["branch"])
        review = mgr.review_task(task, diff, manager=manager)
        approve, reason = bool(review.get("approve")), str(review.get("reason", ""))
        db.update_task(task["id"], review_note=("승인" if approve else "거부") + (f": {reason}" if reason else ""))
        emit("review", {"task_id": task["id"], "approve": approve, "reason": reason})
        if approve:
            approved.append(task)
        else:
            db.update_task(task["id"], status="rejected", reason=f"검토 거부: {reason}")
            emit("task_status", {"task_id": task["id"], "status": "rejected"})
            cleanup(db, task["id"], merged=False)

    # 5. 순차 병합 + 충돌 해결, 6. 정리
    db.update_run(run_id, status="merging")
    for task in approved:
        _merge_one(db, project, task, manager, mgr, emit)

    tasks = db.list_tasks(run_id=run_id)
    status = "done" if tasks and all(t["status"] == "merged" for t in tasks) else "needs_user"
    db.update_run(run_id, status=status, ended_at=time.time(), note=_note(tasks))
    return status
```

**설계 과정**
- 문제: 작업마다 "검토 후 바로 병합"하면, 세 번째 검토에서 관리 AI 오류가 날 때 원본에 두 작업만 합쳐진 상태가 남는다.
- 선택지: 검토·병합 반복과 검토를 모두 끝낸 뒤 병합하기를 비교했다.
- 선택: 두 단계로 나눴다. 검토 중에는 원본을 건드리지 않는다. 병합은 `merge_order` 순서로 하나씩 해서, 앞 병합이 반영된 main을 기준으로 삼고 충돌 원인 작업을 바로 알 수 있게 했다.

**핵심 기능**
1. `done`이 아닌 작업은 건너뛰고 worktree만 정리한다.
2. `diff_text`(변경 비교 결과)를 `review_task`로 검토한다.
3. 승인된 작업을 차례로 `_merge_one`에 넘긴다.
4. 모두 `merged`면 `done`, 아니면 `needs_user`다.

---

## 5. ⑤ 충돌 해결과 사용자 알림

### `merge_with_resolver(project_path, base_branch, branch, message, resolver) -> dict` — `agentdock_mini/gitops.py`

**코드**

```python
def merge_with_resolver(project_path, base_branch, branch, message, resolver) -> dict:
    """branch 를 --no-ff 로 병합하되, 충돌이 나면 resolver 로 파일별 해결을 시도한다.

    resolver(path, text) -> str | None : 충돌 표시가 든 파일 내용을 받아 해결한 전체 내용(불가면 None)
    반환 {"merged": bool, "resolved_files": [...], "unresolved_files": [...]}

    원본 저장소는 끝나면 언제나 '병합 전 상태' 또는 '정상 병합 커밋 상태' 둘 중 하나다.
    하나라도 해결하지 못하면(또는 resolver 가 예외를 내면) git merge --abort 로 완전히 되돌린다.
    """
    if current_branch(project_path) != base_branch:
        raise GitError(f"원본 저장소가 기준 브랜치({base_branch})에 있지 않습니다. "
                       f"먼저 git switch {base_branch} 를 실행하세요.")
    if not is_clean(project_path):
        raise GitError("원본 저장소에 커밋하지 않은 변경이 있어 병합하지 않습니다. 먼저 커밋하거나 정리하세요.")

    result = {"merged": False, "resolved_files": [], "unresolved_files": []}
    proc = git(["merge", "--no-ff", "--no-commit", "-m", message, branch], project_path,
               check=False, identity=True)
    merging = git(["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path, check=False).returncode == 0
    if not merging:
        if proc.returncode == 0:  # 이미 최신(병합할 것이 없음)
            result["merged"] = True
            return result
        raise GitError("병합 실패: " + (proc.stderr or proc.stdout).strip())

    try:
        stages = unmerged_stages(project_path)
        resolved = {}
        for rel in sorted(stages):
            text = _read_text_conflict(project_path, rel, stages[rel])
            new = resolver(rel, text) if text is not None else None
            if not isinstance(new, str) or has_conflict_markers(new):
                result["unresolved_files"].append(rel)
            else:
                resolved[rel] = new
        if result["unresolved_files"]:
            git(["merge", "--abort"], project_path)
            return result

        for rel, new in resolved.items():
            (Path(project_path) / rel).write_bytes(new.encode("utf-8"))
        if resolved:
            git(["add", "--", *resolved], project_path)
            message += "\n\n관리 AI가 충돌 해결: " + ", ".join(resolved)
        git(["commit", "-q", "--no-verify", "-m", message], project_path, identity=True)
    except BaseException:
        # 어떤 실패에도 원본을 병합 전 상태로 되돌린다(Ctrl+C 포함)
        if git(["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path, check=False).returncode == 0:
            git(["merge", "--abort"], project_path, check=False)
        raise
    result["merged"] = True
    result["resolved_files"] = list(resolved)
    return result
```

**설계 과정**
- 문제: 충돌(같은 곳을 다르게 고쳐 Git이 자동으로 못 합치는 상황)이 나면 원본에 반쯤 합쳐진 상태가 남는다.
- 선택지: ① 바로 되돌리기 ② 푼 파일만 반영 ③ 모두 풀리면 커밋, 하나라도 못 풀면 전부 되돌리기.
- 선택: ③. ②는 일부만 합쳐져 더 위험하다. resolver를 인자로 받아 Git 처리와 AI 처리를 나눴다.
- 보장 범위: 예외(Ctrl+C 포함)가 나면 병합을 취소한다. 단, 강제 종료(`SIGKILL`)나 전원 차단 때는 이 코드가 돌지 않는다.

**핵심 기능** (주석 참고)
1. `--no-commit`으로 병합하고 충돌 파일을 구한다.
2. 텍스트 내용 충돌만 resolver에 넘긴다.
3. 하나라도 실패하면 `git merge --abort`, 모두 풀리면 커밋한다.

### `resolve_conflict(path: str, text: str, context: dict, manager: str = "mock")` — `agentdock_mini/manager.py`

**코드** — `resolve_conflict`와 실제 처리를 하는 `_resolve`

```python
def resolve_conflict(path: str, text: str, context: dict, manager: str = "mock"):
    """충돌 표시가 들어 있는 파일 내용 text 의 충돌 블록만 해결한 전체 내용을 돌려준다.

    충돌 블록마다 따로 AI에 묻고, 일반 구간은 AI에게 보내거나 다시 쓰게 하지 않는다.
    블록 하나라도 해결할 수 없거나, AI 호출이 실패하거나, 결과에 충돌 표시가 남으면 None
    (부분 해결 금지). 예외를 던지지 않는다.
    """
    try:
        return _resolve(path, text, context or {}, manager)
    except Exception:  # noqa: BLE001 - 약속: 실패는 None(사용자에게 알림)으로 처리
        return None


def _resolve(path, text, context, manager):
    if manager not in MANAGER_KINDS or not isinstance(text, str):
        return None
    if "\x00" in text or len(text) > CONFLICT_FILE_LIMIT:
        return None                    # 바이너리이거나 너무 큰 파일은 AI에 보내지 않는다
    segments = split_conflicts(text)
    if segments is None:
        return None
    resolutions = []
    for i, seg in enumerate(segments):
        if seg.kind != "conflict":
            continue
        before = segments[i - 1].text if i > 0 and segments[i - 1].kind == "text" else ""
        after = (segments[i + 1].text
                 if i + 1 < len(segments) and segments[i + 1].kind == "text" else "")
        data = {"request": "resolve", "path": path,
                "base_branch": context.get("base_branch", ""), "branch": context.get("branch", ""),
                "task_title": context.get("task_title", ""), "task_input": context.get("task_input", ""),
                "ours_label": seg.ours_label, "theirs_label": seg.theirs_label,
                "before": _context_lines(before, last=True), "ours": seg.ours,
                "base": seg.base, "theirs": seg.theirs, "after": _context_lines(after, last=False)}
        try:
            verdict, value = _ask_json(manager, _fill(RESOLVE_PROMPT, data), None,
                                       _clean_resolution)
        except ManagerError:
            return None
        if verdict != "resolved":
            return None
        resolutions.append(value)
    result = apply_resolutions(segments, resolutions)
    if has_conflict_markers(result):
        return None
    return result
```

**코드** — 결과를 이어 붙이는 `apply_resolutions`

```python
def apply_resolutions(segments, resolutions) -> str:
    """일반 구간은 원문 그대로, 충돌 블록은 resolutions(블록 순서대로의 코드)로 바꿔 이어 붙인다."""
    blocks = [s for s in segments if s.kind == "conflict"]
    if len(blocks) != len(resolutions):
        raise ValueError(f"충돌 블록 {len(blocks)}개에 해결 코드 {len(resolutions)}개")
    out = []
    it = iter(resolutions)
    for seg in segments:
        out.append(seg.text if seg.kind == "text" else _fit_resolution(seg, next(it)))
    return "".join(out)
```

**설계 과정**
- 문제: 파일 전체를 AI에게 다시 쓰게 하면 충돌과 무관한 코드까지 바뀌거나 빠질 수 있다.
- 선택: 충돌 블록만 보낸다. `split_conflicts`가 파일을 일반 구간과 충돌 블록으로 나누고, 블록마다 앞뒤 10줄만 참고로 보낸다. `apply_resolutions`는 일반 구간을 **원문 그대로** 쓴다(`PreservationTest`가 확인). 블록 하나라도 못 풀면 `None`이다.
- 한계: 보장하는 것은 형식(충돌 표시 없음, 블록 밖 원문 보존)뿐이다. 합친 코드가 맞는지는 테스트나 사람이 확인해야 한다.

**핵심 기능**
1. 바이너리나 10만 자 초과 파일은 `None`이다.
2. 블록마다 묻고, `unresolvable`이나 오류면 `None`이다.
3. 이어 붙인 결과에 충돌 표시가 남으면 `None`이다.
4. 예외도 `None`으로 바꿔 병합이 되돌려지게 한다.

---

## 6. ⑥ 정리

### `cleanup_task(project_path, wt, branch, merged: bool) -> str` — `agentdock_mini/gitops.py`

**코드** (보조 함수 `remove_worktree`, `delete_branch` 포함)

```python
def remove_worktree(project_path, wt):
    """worktree 를 지운다(force 없이). 브랜치는 남긴다."""
    if not Path(wt).exists():
        git(["worktree", "prune"], project_path, check=False)
        return
    git(["worktree", "remove", str(wt)], project_path)

def delete_branch(project_path, branch):
    """병합된 브랜치만 지운다(git branch -d, 안전 삭제). 병합 안 된 브랜치면 GitError."""
    if branch and branch_exists(project_path, branch):
        git(["branch", "-d", branch], project_path)


def cleanup_task(project_path, wt, branch, merged: bool) -> str:
    """사용이 끝난 작업을 정리하고 무엇을 했는지 한 문장으로 돌려준다.

    merged=True : worktree 와 브랜치를 모두 지운다(worktree remove 는 force 없이, branch -d 는 안전 삭제).
    merged=False: worktree 만 지우고 브랜치는 남긴다(거부·충돌·실패 — 사용자가 직접 볼 수 있게).
    """
    if wt:
        remove_worktree(project_path, wt)
        try:  # 마지막 worktree 였으면 비어 있는 <프로젝트>.worktrees 폴더도 지운다(비어 있을 때만 지워짐)
            Path(wt).parent.rmdir()
        except OSError:
            pass
    if merged:
        delete_branch(project_path, branch)
        return "worktree 와 브랜치를 정리했습니다."
    return f"worktree 를 정리했습니다(브랜치 {branch} 는 남김)." if branch else "worktree 를 정리했습니다."
```

**설계 과정**
- 문제: 작업 폴더와 브랜치가 계속 쌓인다. 그렇다고 마구 지우면 합치지 못한 작업이 사라진다.
- 선택지: 강제 삭제(`--force`, `branch -D`)와 Git의 안전 삭제를 비교했다.
- 선택: 안전 삭제. force 없는 `worktree remove`는 커밋 안 된 변경이 있으면 거부되고, `branch -d`는 병합 안 된 브랜치를 지우지 않는다. 병합된 작업만 브랜치까지 지우고, 거부·충돌 작업은 브랜치를 남겨 사용자가 `git merge`로 직접 볼 수 있게 했다.

**핵심 기능**
1. worktree를 지운다(이미 없으면 `prune`).
2. 빈 `<프로젝트>.worktrees` 폴더를 지운다.
3. `merged=True`면 브랜치도 안전 삭제한다.
4. 한 일을 한 문장으로 돌려준다.

---

## 7. 충돌을 막는 3중 장치 요약

| 단계 | 장치 | 함수 |
| --- | --- | --- |
| 실행 전 (예방) | 관리 AI가 서로 다른 파일을 맡도록 작업을 나눔 | `plan_tasks` |
| 실행 중 (격리) | 작업마다 별도 브랜치와 폴더. 실행 중에 같은 파일을 동시에 덮어쓰지 않음 | `create_worktree`, `_run_task` |
| 병합 전 (경고) | 같은 파일을 고친 작업을 해시 테이블로 탐지 | `find_overlaps` |
| 병합 중 (해결·복구) | 충돌 블록만 AI가 해결하고, 실패하면 원본을 병합 전 상태로 되돌린 뒤 사용자에게 알림 | `merge_with_resolver`, `resolve_conflict` |

- `auto` 흐름에서 자동으로 작동하는 장치는 예방·격리·해결의 세 가지다. 병합 전 경고(`find_overlaps`)는 CLI `check` 명령과 GUI의 겹침 검사에서 따로 실행한다. 해시 테이블(키로 값을 빠르게 찾는 자료 구조)은 C로 직접 만들었고(`c/hashset.c`의 `hs_insert`: FNV-1a 해시, 체이닝, 3/4을 넘으면 2배로 재해싱), 파일이 n개일 때 평균 O(n)이다.
- 각 장치는 충돌을 **줄이거나 안전하게 처리**하는 것이지 없애는 것이 아니다. 예방은 AI가 규칙을 지킬 때만 효과가 있고, 격리는 AI가 자기 폴더 밖의 경로를 직접 고치는 것까지 막지는 않는다(`agentrun`은 작업 폴더로 이동만 하고 접근을 제한하지 않는다).

---

## 8. 한계와 검증

### 설명과 실제 동작이 다른 부분 (report.md 8장)

| 설명 | 실제 코드 |
| --- | --- |
| 관리 AI가 각 브랜치를 검토하고 순서대로 병합한다 | 검토를 **모두 먼저** 끝낸 뒤 승인된 작업만 순서대로 병합한다(`merge_run`). 검토 중 관리 AI 오류가 나도 원본이 반쯤 병합된 상태가 되지 않게 하려는 설계다 |
| 충돌이 나면 관리 AI가 충돌 부분만 해결한다 | **텍스트 내용 충돌**만 관리 AI에 보낸다. 삭제와 수정, 이름 바꾸기, 바이너리 충돌과 10만 자를 넘는 파일은 해결 불가로 처리해 원본을 되돌리고 사용자에게 알린다 |
| 관리 AI가 작업을 나누고 지휘한다 | 관리 AI는 분할 한 번, 작업마다 검토 한 번, 충돌 블록마다 한 번 묻고 JSON으로 답받는다. 결과를 보고 다시 나누거나 재시도를 지시하는 대화형 오케스트레이션(desktop의 MCP 위임)은 없다 |
| 관리 AI가 충돌을 해결한다 | 프로그램은 형식(충돌 표시 없음, 블록 밖 원문 보존)만 보장한다. AI가 합친 코드가 실제로 맞는지는 병합 뒤 테스트를 돌리거나 사람이 확인해야 한다 |
| 사용자가 작업을 입력하면 저장소를 자동으로 만든다 | `auto`에 등록되지 않은 폴더 경로를 주거나 `project add`로 등록할 때 만든다. `--no-init`을 주면 만들지 않는다 |

이번에 코드를 다시 대조하면서 찾은 차이는 맨 끝 "수정 사항"에 따로 적었다.

### 테스트 결과 (2026-11-12 다시 실행)

- `make test`가 모두 통과했다. C 해시 셋 단위 테스트 통과, C 통합 테스트(agentrun, overlap) **51개**, Python 테스트 **145개**다.
  valgrind(메모리 누수 검사 도구)는 설치돼 있지 않아 누수 검사는 건너뛰었다.
- 임시 폴더에서 `auto`를 mock 관리 AI와 mock 작업자로 실행해 두 경우를 확인했다.
  - `"app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성"`: 3개로 분할 → 3개 승인 → t2의 `app.py` 충돌을 관리 AI가 해결해 병합 → run `done`. worktree와 작업 브랜치는 모두 정리됐고 `main`만 남았다.
  - `"app.py 에 로그인 추가, app.py 에 결제 해결불가"`: t1 병합 → t2 충돌 해결 실패 → t2 `conflict`, run `needs_user`, 사용자 알림 출력. 원본은 t2 병합 전 상태로 깨끗하게 남았고, 브랜치 `mini/t2-app-py`는 남아 있다.
- 한계: 시연과 테스트는 mock(항상 같은 답을 내는 가짜 AI)으로 했다. 실제 claude·codex를 관리 AI로 쓸 때의 답 품질은 이 테스트로 확인되지 않는다.

---

## 수정 사항 (report.md와 실제 코드가 다른 곳)

실제 코드를 따랐다. report.md는 고치지 않았다.

1. **`merge_run`의 정리 호출**: report.md는 `merge_run`이 `cleanup_task`를 직접 부른다고 썼지만, 실제로는 `actions.cleanup(db, task_id, merged)`를 부르고 이것이 `gitops.cleanup_task`를 감싼다(정리 실패를 예외 대신 문장으로 바꿈). 병합 성공·실패 처리와 사용자 알림도 `merge_run` 안이 아니라 보조 함수 `_merge_one`에 있다.
2. **`merge_run` 시그니처**: report.md는 `merge_run(db, run_id, manager)`로 줄여 썼다. 실제는 `merge_run(db, run_id, manager="mock", on_event=None, mgr=None) -> str`이다.
3. **`claim_task`의 SQL**: report.md의 `UPDATE tasks SET status='running' WHERE id=? AND status='queued'`와 달리, 실제 문장은 `started_at`(시작 시각)과 `reason = NULL`도 함께 바꾼다. 원자적이라는 설명은 그대로 맞다.
4. **`agentrun` 취소 신호**: report.md는 "시간 초과나 취소가 들어오면 `kill(-pgid, SIGTERM)`"이라고 썼다. 실제로는 시간 초과일 때만 `SIGTERM`이고, 취소는 `agentrun`이 받은 신호(`SIGINT` 또는 `SIGTERM`)를 그대로 그룹에 전달한다. 자식이 끝난 뒤 0.5초가 지나도 손자가 남아 있을 때도 그룹에 `SIGTERM`을 보낸다.
5. **`find_overlaps`의 위치**: report.md 7장은 병합 전 경고를 3중 장치에 넣었지만, `run_goal`/`merge_run`(`auto`)은 `find_overlaps`를 부르지 않는다. CLI `check`와 GUI에서만 쓰인다.
6. **표현 조정**: report.md의 "원천적으로 생기지 않는다/불가능"은 "실행 중에 같은 파일을 동시에 덮어쓰지 않음"으로 고쳤다. 폴더를 나눌 뿐 AI의 파일 접근을 제한하지는 않기 때문이다. "원본을 완전히 되돌린다"도 "프로그램 안의 예외에 대해"라는 범위를 붙였다.
7. **`resolve_conflict` 반환 표기**: report.md의 `-> str | None`은 실제 코드에 타입 표기로 붙어 있지 않고 docstring에만 적혀 있다. 이 보고서의 제목은 실제 시그니처를 따랐다.
8. **C 코드의 중략 표시**: 과제 지시의 `# ... (중략: …)`은 C에서 주석이 아니므로, C 코드 블록에서는 같은 내용을 `/* ... (중략: …) */`로 적었다.
