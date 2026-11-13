"""tkinter 화면:  python -m agentdock_mini gui

 ┌ 프로젝트 ┐┌──── 작업 표 ────┐┌ 로그 | 변경 | 겹침 | 전체 작업 ┐
 │ 목록     ││ ID 제목 ... 상태 ││                               │
 │ [추가]   ││                 ││                               │
 └──────────┘└─────────────────┘└───────────────────────────────┘
  전체 작업: [..............]  관리 AI:[claude] 작업 AI:[claude] [관리 AI로 실행] [중단]
  [작업 추가] [실행] [취소] [병합]   동시 실행: [2]

화면이 멈추지 않도록 오래 걸리는 일(실행, 병합, 겹침 검사)은 백그라운드 스레드에서 하고,
그 결과는 queue.Queue 에 넣은 뒤 root.after() 로 주기적으로 꺼내 화면에 반영한다.
tkinter 위젯은 화면 스레드에서만 만진다.
화면과 무관한 판단·문자열 만들기는 gui_logic.py 에 있다(tkinter 없이 테스트 가능).
"""
import queue
import threading
import tkinter as tk
from tkinter import filedialog, messagebox, simpledialog, ttk

from . import gitops
from .actions import REPO_CREATED_MSG, ActionError, add_project, merge_task, task_changes
from . import pipeline
from .db import AGENTS, DEFAULT_TIMEOUT
from .gui_logic import (FINISHED_STATUSES, STATUS_COLORS, close_needs_confirm, default_project_name,
                        diff_chunks, log_tag, merge_block_reason, merge_confirm_message,
                        needs_user_message, overlap_chunks, parse_parallel, parse_task_form,
                        pipeline_event_lines, run_finished_is_alert, status_bar_text, task_row)
from .overlap import check_project
from .runner import MINI_DIR, NO_AI_MSG, RunnerError, default_ai, ensure_built
from .scheduler import Scheduler, cancel_task

POLL_MS = 150           # 큐 확인 주기
REFRESH_MS = 1000       # DB 다시 읽기 주기(다른 터미널에서 바뀐 상태 반영)
USER_ERRORS = (ActionError, gitops.GitError, RunnerError, ValueError, pipeline.RunStopped)


class App:
    def __init__(self, root, db):
        self.root = root
        self.db = db
        self.events = queue.Queue()      # 백그라운드 스레드 → 화면
        self.run_thread = None
        self.auto_thread = None          # 관리 AI 자동 흐름 스레드
        self.auto_stop = threading.Event()
        self.idle_text = "준비"            # 실행 중이 아닐 때 상태 표시줄 글
        self.projects = []
        self.shown_task = None           # 오른쪽에 보여 주는 작업 ID
        self.shown_seq = 0               # 로그를 어디까지 보여 줬는지
        self._logs_pending = False       # 이번 큐 처리에서 보여 줄 새 로그가 있는지
        self._rows = {}                  # 작업 표에 그려 둔 줄(iid → (값, 상태)), 바뀐 줄만 다시 그린다

        root.title("AgentDock Mini")
        root.geometry("1200x680")
        root.minsize(900, 500)
        self._build()
        Scheduler(db).recover_stale()  # 지난번에 비정상 종료된 작업 정리
        self.refresh_projects()
        self.root.after(POLL_MS, self._poll)
        self.root.after(REFRESH_MS, self._periodic_refresh)
        root.protocol("WM_DELETE_WINDOW", self.on_close)

    # ---------- 화면 구성 ----------

    def _build(self):
        main = ttk.PanedWindow(self.root, orient=tk.HORIZONTAL)
        main.pack(fill=tk.BOTH, expand=True, padx=6, pady=6)

        # 왼쪽: 프로젝트
        left = ttk.Frame(main)
        ttk.Label(left, text="프로젝트").pack(anchor=tk.W)
        self.project_list = tk.Listbox(left, exportselection=False, width=22)
        self.project_list.pack(fill=tk.BOTH, expand=True)
        self.project_list.bind("<<ListboxSelect>>", lambda e: self.refresh_tasks())
        ttk.Button(left, text="프로젝트 추가", command=self.on_add_project).pack(fill=tk.X, pady=(4, 0))
        main.add(left, weight=1)

        # 가운데: 작업 표
        center = ttk.Frame(main)
        ttk.Label(center, text="작업").pack(anchor=tk.W)
        cols = ("id", "title", "agent", "status", "branch")
        self.tree = ttk.Treeview(center, columns=cols, show="headings", selectmode="browse")
        for col, text, w in (("id", "ID", 50), ("title", "제목", 200), ("agent", "에이전트", 70),
                             ("status", "상태", 70), ("branch", "브랜치", 200)):
            self.tree.heading(col, text=text)
            self.tree.column(col, width=w, stretch=(col in ("title", "branch")))
        for status, color in STATUS_COLORS.items():
            self.tree.tag_configure(status, foreground=color)
        self.tree.pack(fill=tk.BOTH, expand=True)
        self.tree.bind("<<TreeviewSelect>>", lambda e: self.show_task(self.selected_task()))
        main.add(center, weight=3)

        # 오른쪽: 탭
        right = ttk.Notebook(main)
        self.log_text = self._text_tab(right, "로그")
        self.log_text.tag_configure("stderr", foreground="#dc2626")
        self.log_text.tag_configure("system", foreground="#6b7280")

        diff_frame = ttk.Frame(right)
        self.diff_files = tk.Listbox(diff_frame, height=5)
        self.diff_files.pack(fill=tk.X)
        self.diff_text = self._scrolled_text(diff_frame)
        self.diff_text.tag_configure("add", foreground="#16a34a")
        self.diff_text.tag_configure("del", foreground="#dc2626")
        self.diff_text.tag_configure("hunk", foreground="#2563eb")
        ttk.Button(diff_frame, text="변경 다시 읽기",
                   command=lambda: self.show_diff(self.shown_task)).pack(fill=tk.X)
        right.add(diff_frame, text="변경 파일·diff")

        overlap_frame = ttk.Frame(right)
        ttk.Button(overlap_frame, text="겹침 검사", command=self.on_check).pack(fill=tk.X)
        self.overlap_text = self._scrolled_text(overlap_frame)
        self.overlap_text.tag_configure("warn", foreground="#d97706")
        right.add(overlap_frame, text="겹침 경고")
        self.auto_text = self._text_tab(right, "전체 작업")
        self.auto_text.tag_configure("warn", foreground="#be123c")
        self.notebook = right
        main.add(right, weight=3)

        # 아래 첫 줄: 전체 작업 → 관리 AI 로 실행
        auto = ttk.Frame(self.root)
        auto.pack(fill=tk.X, padx=6, pady=(0, 4))
        ttk.Label(auto, text="전체 작업:").pack(side=tk.LEFT)
        self.goal_var = tk.StringVar()
        ttk.Entry(auto, textvariable=self.goal_var).pack(side=tk.LEFT, fill=tk.X, expand=True, padx=(2, 8))
        # 실제 AI(설치된 claude, 없으면 codex)가 기본. 없으면 claude 로 두어 실행 때 설치 안내가 나오게 한다.
        self.manager_var = tk.StringVar(value=default_ai() or "claude")
        self.worker_var = tk.StringVar(value=default_ai() or "claude")
        for text, var, values in (("관리 AI:", self.manager_var, pipeline.MANAGER_CHOICES),
                                  ("작업 AI:", self.worker_var, pipeline.WORKER_CHOICES)):
            ttk.Label(auto, text=text).pack(side=tk.LEFT)
            ttk.Combobox(auto, textvariable=var, values=values, state="readonly",
                         width=7).pack(side=tk.LEFT, padx=(2, 8))
        ttk.Button(auto, text="관리 AI로 실행", command=self.on_auto).pack(side=tk.LEFT, padx=(0, 4))
        ttk.Button(auto, text="중단", command=self.on_auto_stop).pack(side=tk.LEFT)

        # 아래: 버튼과 상태 표시줄
        bottom = ttk.Frame(self.root)
        bottom.pack(fill=tk.X, padx=6, pady=(0, 6))
        for text, cmd in (("작업 추가", self.on_add_task), ("실행", self.on_run),
                          ("취소", self.on_cancel), ("병합", self.on_merge)):
            ttk.Button(bottom, text=text, command=cmd).pack(side=tk.LEFT, padx=(0, 4))
        ttk.Label(bottom, text="동시 실행:").pack(side=tk.LEFT, padx=(12, 2))
        self.parallel = tk.StringVar(value="2")  # 숫자가 아닌 값도 받아서 parse_parallel 로 확인
        ttk.Spinbox(bottom, from_=1, to=8, width=3, textvariable=self.parallel).pack(side=tk.LEFT)
        self.status_var = tk.StringVar(value="준비")
        ttk.Label(bottom, textvariable=self.status_var).pack(side=tk.RIGHT)

    def _scrolled_text(self, parent):
        frame = ttk.Frame(parent)
        frame.pack(fill=tk.BOTH, expand=True)
        text = tk.Text(frame, wrap=tk.NONE, state=tk.DISABLED, font=("monospace", 10))
        ys = ttk.Scrollbar(frame, orient=tk.VERTICAL, command=text.yview)
        xs = ttk.Scrollbar(frame, orient=tk.HORIZONTAL, command=text.xview)
        text.configure(yscrollcommand=ys.set, xscrollcommand=xs.set)
        ys.pack(side=tk.RIGHT, fill=tk.Y)
        xs.pack(side=tk.BOTTOM, fill=tk.X)
        text.pack(fill=tk.BOTH, expand=True)
        return text

    def _text_tab(self, notebook, title):
        frame = ttk.Frame(notebook)
        text = self._scrolled_text(frame)
        notebook.add(frame, text=title)
        return text

    @staticmethod
    def _set_text(widget, chunks):
        """chunks: [(문자열, 태그 또는 None), ...] 로 내용을 바꾼다."""
        widget.configure(state=tk.NORMAL)
        widget.delete("1.0", tk.END)
        for text, tag in chunks:
            widget.insert(tk.END, text, tag or ())
        widget.configure(state=tk.DISABLED)

    # ---------- 데이터 읽기 ----------

    def selected_project(self):
        sel = self.project_list.curselection()
        return self.projects[sel[0]] if sel else None

    def selected_task(self):
        sel = self.tree.selection()
        return int(sel[0]) if sel else None

    def refresh_projects(self, select_id=None):
        current = self.selected_project()
        select_id = select_id or (current["id"] if current else None)
        self.projects = self.db.list_projects()
        self.project_list.delete(0, tk.END)
        for i, p in enumerate(self.projects):
            self.project_list.insert(tk.END, p["name"])
            if p["id"] == select_id:
                self.project_list.selection_set(i)
        if self.projects and not self.project_list.curselection():
            self.project_list.selection_set(0)
        self.refresh_tasks()

    def refresh_tasks(self):
        project = self.selected_project()
        keep = self.selected_task()
        tasks = self.db.list_tasks(project["id"]) if project else []
        ids = {str(t["id"]) for t in tasks}
        for iid in self.tree.get_children():
            if iid not in ids:
                self.tree.delete(iid)
                self._rows.pop(iid, None)
        for t in tasks:
            row = (task_row(t), t["status"])
            iid = str(t["id"])
            if self._rows.get(iid) == row and self.tree.exists(iid):
                continue  # 1초마다 다시 읽어도 바뀌지 않은 줄은 건드리지 않는다
            if self.tree.exists(iid):
                self.tree.item(iid, values=row[0], tags=(row[1],))
            else:
                self.tree.insert("", tk.END, iid=iid, values=row[0], tags=(row[1],))
            self._rows[iid] = row
        if keep and self.tree.exists(str(keep)):
            self.tree.selection_set(str(keep))
        elif self.shown_task and not self.tree.exists(str(self.shown_task)):
            self.show_task(None)
        self.status_var.set(status_bar_text(tasks, self._run_busy(), self.idle_text))

    def _run_busy(self):
        return any(th is not None and th.is_alive() for th in (self.run_thread, self.auto_thread))

    def show_task(self, task_id):
        """오른쪽 탭에 작업의 로그와 변경을 보여 준다."""
        if task_id != self.shown_task:
            self.shown_task = task_id
            self.shown_seq = 0
            self._set_text(self.log_text, [])
            self.show_diff(task_id)
        self.append_new_logs()

    def append_new_logs(self):
        if self.shown_task is None:
            return
        rows = self.db.get_logs(self.shown_task, after_seq=self.shown_seq)
        if not rows:
            return
        at_bottom = self.log_text.yview()[1] >= 0.999
        self.log_text.configure(state=tk.NORMAL)
        for r in rows:
            self.log_text.insert(tk.END, r["line"] + "\n", log_tag(r["stream"]) or ())
            self.shown_seq = r["seq"]
        self.log_text.configure(state=tk.DISABLED)
        if at_bottom:
            self.log_text.see(tk.END)

    def show_diff(self, task_id):
        self.diff_files.delete(0, tk.END)
        if task_id is None:
            self._set_text(self.diff_text, [])
            return
        try:
            files, diff = task_changes(self.db, task_id)
        except USER_ERRORS as e:
            self._set_text(self.diff_text, [(str(e), None)])
            return
        for f in files:
            self.diff_files.insert(tk.END, f)
        self._set_text(self.diff_text, diff_chunks(diff))

    # ---------- 백그라운드 → 화면 ----------

    def _poll(self):
        # 처리 중 예외가 나도 다음 확인은 반드시 예약한다(안 그러면 화면 갱신이 영원히 멈춘다).
        try:
            self._drain_events()
        finally:
            self.root.after(POLL_MS, self._poll)

    def _drain_events(self):
        changed = False
        self._logs_pending = False
        try:
            while True:
                kind, task_id, data = self.events.get_nowait()
                if kind == "log":
                    if task_id == self.shown_task:
                        self._logs_pending = True  # 줄마다 DB 를 읽지 않고 큐를 다 비운 뒤 한 번만 읽는다
                elif kind == "status":
                    changed = True
                    if task_id == self.shown_task and data in FINISHED_STATUSES:
                        self.show_diff(task_id)
                elif kind == "finished":
                    changed = True
                elif kind == "error":
                    messagebox.showerror("AgentDock Mini", data)
                elif kind == "info":
                    messagebox.showinfo("AgentDock Mini", data)
                elif kind == "overlap":
                    self._show_overlap(data)
                elif kind == "pipeline":
                    changed = self._show_pipeline_event(task_id, data) or changed
                elif kind == "merged":
                    changed = True
                    self.show_diff(self.shown_task)
        except queue.Empty:
            pass
        if self._logs_pending:
            self.append_new_logs()
        if changed:
            self.refresh_tasks()

    def _periodic_refresh(self):
        try:
            self.refresh_tasks()
            self.append_new_logs()
        finally:
            self.root.after(REFRESH_MS, self._periodic_refresh)

    def _background(self, func, *args):
        """func 를 스레드에서 실행하고, 사용자 오류는 큐로 화면에 알린다."""
        def target():
            try:
                func(*args)
            except USER_ERRORS as e:
                self.events.put(("error", None, str(e)))
            except Exception as e:  # 예상 못 한 오류도 창이 죽지 않게
                self.events.put(("error", None, f"예상하지 못한 오류: {e}"))
        th = threading.Thread(target=target, daemon=True)
        th.start()
        return th

    def _show_pipeline_event(self, kind, data):
        """자동 흐름 이벤트를 '전체 작업' 탭에 쓰고, 필요하면 알림 창을 띄운다. 작업 표를 새로 그려야 하면 True."""
        if kind == "log":  # 하위 작업 로그는 작업을 선택하면 로그 탭에서 본다
            if data["task_id"] == self.shown_task:
                self._logs_pending = True
            return False
        lines = pipeline_event_lines(kind, data)
        if lines:
            tag = "warn" if kind == "needs_user" else None
            self.auto_text.configure(state=tk.NORMAL)
            for line in lines:
                self.auto_text.insert(tk.END, line + "\n", tag or ())
            self.auto_text.configure(state=tk.DISABLED)
            self.auto_text.see(tk.END)
        if kind == "project":
            self.refresh_projects()
        elif kind == "needs_user":
            messagebox.showwarning("사용자 확인 필요", needs_user_message(data))
        elif kind == "finished":
            self.idle_text = lines[1].strip() if len(lines) > 1 else "자동 흐름 끝"  # 다음 실행 전까지 보인다
            self.status_var.set(self.idle_text)
            if run_finished_is_alert(data) and data["status"] == "failed":
                messagebox.showwarning("전체 작업", "\n".join(lines).strip())
        elif kind in ("merge", "task_status") and data["task_id"] == self.shown_task:
            self.show_diff(self.shown_task)
        return kind in ("plan", "task_status", "merge", "finished")

    # ---------- 버튼 ----------

    def on_auto(self):
        if self.auto_thread and self.auto_thread.is_alive():
            messagebox.showinfo("관리 AI로 실행", "이미 전체 작업을 처리하고 있습니다. 끝난 뒤 다시 실행하세요.")
            return
        goal = self.goal_var.get().strip()
        if not goal:
            messagebox.showwarning("관리 AI로 실행", "전체 작업 내용을 입력하세요.")
            return
        try:
            parallel = parse_parallel(self.parallel.get())
        except ValueError as e:
            messagebox.showwarning("관리 AI로 실행", str(e))
            return
        project = self.selected_project()
        key = project["name"] if project else filedialog.askdirectory(title="프로젝트 폴더 선택", mustexist=True)
        if not key:
            return
        self.auto_stop = threading.Event()
        self.notebook.select(self.auto_text.master.master)  # '전체 작업' 탭으로
        self._set_text(self.auto_text, [(f"전체 작업: {goal}\n", None)])
        on_event = lambda k, d: self.events.put(("pipeline", k, d))  # noqa: E731
        manager, worker, stop = self.manager_var.get(), self.worker_var.get(), self.auto_stop

        def work():
            try:
                pipeline.run_goal(self.db, key, goal, manager=manager, worker_agent=worker,
                                  parallel=parallel, on_event=on_event, stop=stop)
            except Exception as e:
                if type(e).__name__ == "ManagerError":
                    raise ActionError(f"관리 AI 오류: {e}") from e
                raise
        self.auto_thread = self._background(work)
        self.status_var.set("관리 AI 실행 시작")

    def on_auto_stop(self):
        if self.auto_thread and self.auto_thread.is_alive():
            self.auto_stop.set()
            self.status_var.set("중단하는 중...")

    def on_add_project(self):
        path = filedialog.askdirectory(title="프로젝트 폴더 선택", mustexist=True)
        if not path:
            return
        name = simpledialog.askstring("프로젝트 추가", "프로젝트 이름:",
                                      initialvalue=default_project_name(path), parent=self.root)
        if not name:
            return
        try:  # Git 저장소가 아니면 자동으로 git init 과 첫 커밋을 만든다
            p = add_project(self.db, name.strip(), path)
        except USER_ERRORS as e:
            messagebox.showerror("프로젝트 추가 실패", str(e))
            return
        self.refresh_projects(select_id=p["id"])
        if p["created_repo"]:
            messagebox.showinfo("프로젝트 추가", f"{REPO_CREATED_MSG}.\n{p['path']}")

    def on_add_task(self):
        project = self.selected_project()
        if not project:
            messagebox.showinfo("작업 추가", "먼저 프로젝트를 추가하고 선택하세요.")
            return
        TaskDialog(self.root, project, self._create_task)

    def _create_task(self, project, title, agent, text, timeout):
        try:
            tid = self.db.add_task(project["id"], title, agent, text, timeout=timeout)
        except USER_ERRORS as e:
            messagebox.showerror("작업 추가 실패", str(e))
            return False
        self.refresh_tasks()
        self.tree.selection_set(str(tid))
        return True

    def on_run(self):
        if self.run_thread and self.run_thread.is_alive():
            messagebox.showinfo("실행", "이미 실행 중입니다. 새로 추가한 작업은 자동으로 이어서 실행됩니다.")
            return
        try:
            parallel = parse_parallel(self.parallel.get())
        except ValueError as e:
            messagebox.showwarning("실행", str(e))
            return
        project = self.selected_project()
        scheduler = Scheduler(self.db, parallel=parallel,
                              on_event=lambda k, t, d: self.events.put((k, t, d)))
        self.run_thread = self._background(scheduler.run_queued, project["id"] if project else None)
        self.status_var.set("실행 시작")

    def on_cancel(self):
        tid = self.selected_task()
        if tid is None:
            return
        try:
            self.status_var.set(cancel_task(self.db, tid))
        except USER_ERRORS as e:
            messagebox.showwarning("취소", str(e))
        self.refresh_tasks()

    def on_merge(self):
        tid = self.selected_task()
        if tid is None:
            return
        task = self.db.get_task(tid)
        if task is None:  # 그 사이 다른 곳에서 지워졌다
            self.refresh_tasks()
            return
        reason = merge_block_reason(task)
        if reason:
            messagebox.showwarning("병합", reason)
            return
        try:
            files, _ = task_changes(self.db, tid)
        except USER_ERRORS as e:
            messagebox.showerror("병합", str(e))
            return
        if not messagebox.askyesno("병합 승인", merge_confirm_message(task, files)):
            return

        def work():
            try:
                self.events.put(("info", None, merge_task(self.db, tid)))
            except gitops.MergeConflict as e:
                self.events.put(("error", None, str(e)))
            self.events.put(("merged", tid, None))
        self._background(work)

    def on_check(self):
        project = self.selected_project()
        if not project:
            return
        self._set_text(self.overlap_text, [("검사 중...\n", None)])
        self._background(lambda: self.events.put(("overlap", None, check_project(self.db, project))))

    def _show_overlap(self, result):
        self._set_text(self.overlap_text, overlap_chunks(result))

    def on_close(self):
        running = self.db.list_tasks(status="running")
        auto_busy = self.auto_thread is not None and self.auto_thread.is_alive()
        if auto_busy:
            if not messagebox.askyesno("종료", "관리 AI 자동 흐름이 진행 중입니다. 중단하고 종료할까요?\n"
                                       "(실행 중인 하위 작업은 취소되고, 남은 작업은 병합하지 않습니다)"):
                return
            self.auto_stop.set()
            self.auto_thread.join(pipeline.STOP_WAIT + 5)
            running = self.db.list_tasks(status="running")
        if close_needs_confirm(len(running), self.run_thread is not None and self.run_thread.is_alive()):
            if not messagebox.askyesno("종료", f"실행 중인 작업 {len(running)}개를 취소하고 종료할까요?"):
                return
            for t in running:
                try:
                    cancel_task(self.db, t["id"])
                except USER_ERRORS:
                    pass
            for t in self.db.list_tasks(status="queued"):
                self.db.cancel_if_queued(t["id"])
            self.run_thread.join(10)
        self.root.destroy()


class TaskDialog(tk.Toplevel):
    """작업 추가 창: 제목, 에이전트, 프롬프트/명령, 시간 제한"""

    def __init__(self, parent, project, on_ok):
        super().__init__(parent)
        self.project = project
        self.on_ok = on_ok
        self.title(f"작업 추가 — {project['name']}")
        self.transient(parent)
        self.resizable(True, False)

        frm = ttk.Frame(self, padding=10)
        frm.pack(fill=tk.BOTH, expand=True)
        frm.columnconfigure(1, weight=1)

        ttk.Label(frm, text="제목").grid(row=0, column=0, sticky=tk.W)
        self.title_var = tk.StringVar()
        title_entry = ttk.Entry(frm, textvariable=self.title_var, width=50)
        title_entry.grid(row=0, column=1, sticky=tk.EW, pady=2)

        ttk.Label(frm, text="에이전트").grid(row=1, column=0, sticky=tk.W)
        self.agent_var = tk.StringVar(value=default_ai() or "claude")
        ttk.Combobox(frm, textvariable=self.agent_var, values=AGENTS,
                     state="readonly", width=10).grid(row=1, column=1, sticky=tk.W, pady=2)

        ttk.Label(frm, text="프롬프트/명령").grid(row=2, column=0, sticky=tk.NW)
        self.input_text = tk.Text(frm, height=5, width=50)
        self.input_text.grid(row=2, column=1, sticky=tk.EW, pady=2)

        ttk.Label(frm, text="시간 제한(초)").grid(row=3, column=0, sticky=tk.W)
        self.timeout_var = tk.StringVar(value=str(DEFAULT_TIMEOUT))
        ttk.Entry(frm, textvariable=self.timeout_var, width=8).grid(row=3, column=1, sticky=tk.W, pady=2)

        ttk.Label(frm, foreground="#6b7280",
                  text="claude·codex: 프롬프트대로 AI가 작업 폴더의 파일을 고칩니다. "
                       "shell: 명령을 그대로 실행합니다. mock: 시연용 가짜 AI.").grid(row=4, column=0, columnspan=2, sticky=tk.W)

        btns = ttk.Frame(frm)
        btns.grid(row=5, column=0, columnspan=2, sticky=tk.E, pady=(8, 0))
        ttk.Button(btns, text="추가", command=self.submit).pack(side=tk.LEFT, padx=4)
        ttk.Button(btns, text="닫기", command=self.destroy).pack(side=tk.LEFT)

        title_entry.focus_set()
        self.grab_set()

    def submit(self):
        try:
            title, text, timeout = parse_task_form(self.title_var.get(),
                                                   self.input_text.get("1.0", tk.END),
                                                   self.timeout_var.get())
        except ValueError as e:
            messagebox.showwarning("작업 추가", str(e), parent=self)
            return
        if self.on_ok(self.project, title, self.agent_var.get(), text, timeout):
            self.destroy()


def main(db):
    try:
        root = tk.Tk(className="agentdock-mini")  # 바로가기(StartupWMClass)와 창을 묶는 이름
    except tk.TclError as e:
        raise ActionError(f"창을 열 수 없습니다({e}). WSL 에서는 WSLg(Windows 11) 또는 X 서버가 필요합니다.")
    _set_icon(root)
    try:  # 앱 첫 실행: C 실행기가 없으면 직접 빌드한다
        if ensure_built():
            messagebox.showinfo("AgentDock Mini", "처음 실행이라 C 실행기(agentrun, overlap)를 빌드했습니다.")
    except RunnerError as e:
        messagebox.showerror("AgentDock Mini", str(e))
        root.destroy()
        return
    App(root, db)
    if default_ai() is None:
        messagebox.showwarning("AgentDock Mini", NO_AI_MSG.replace("--manager mock --agent mock",
                                                                   "관리 AI·작업 AI 를 mock 으로 바꾸세요"))
    root.mainloop()


def _set_icon(root):
    icon = MINI_DIR / "assets" / "agentdock.png"
    try:
        root.iconphoto(True, tk.PhotoImage(file=str(icon)))
    except (tk.TclError, OSError):
        pass  # 아이콘이 없어도 앱은 연다
