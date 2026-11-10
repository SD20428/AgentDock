"""tkinter 화면:  python -m agentdock_mini gui

 ┌ 프로젝트 ┐┌──── 작업 표 ────┐┌ 로그 | 변경 | 겹침 ┐
 │ 목록     ││ ID 제목 ... 상태 ││                   │
 │ [추가]   ││                 ││                   │
 └──────────┘└─────────────────┘└───────────────────┘
  [작업 추가] [실행] [취소] [병합]   동시 실행: [2]

화면이 멈추지 않도록 오래 걸리는 일(실행, 병합, 겹침 검사)은 백그라운드 스레드에서 하고,
그 결과는 queue.Queue 에 넣은 뒤 root.after() 로 주기적으로 꺼내 화면에 반영한다.
tkinter 위젯은 화면 스레드에서만 만진다.
"""
import queue
import threading
import tkinter as tk
from tkinter import filedialog, messagebox, simpledialog, ttk

from . import gitops
from .actions import ActionError, add_project, merge_task, task_changes
from .db import AGENTS, DEFAULT_TIMEOUT, STATUS_LABELS, task_label
from .overlap import check_project, josa
from .runner import RunnerError
from .scheduler import Scheduler, cancel_task

STATUS_COLORS = {
    "queued": "#6b7280",     # 회색
    "running": "#2563eb",    # 파랑
    "done": "#16a34a",       # 초록
    "failed": "#dc2626",     # 빨강
    "cancelled": "#d97706",  # 주황
    "merged": "#7c3aed",     # 보라
}
POLL_MS = 150           # 큐 확인 주기
REFRESH_MS = 1000       # DB 다시 읽기 주기(다른 터미널에서 바뀐 상태 반영)
USER_ERRORS = (ActionError, gitops.GitError, RunnerError, ValueError)


class App:
    def __init__(self, root, db):
        self.root = root
        self.db = db
        self.events = queue.Queue()      # 백그라운드 스레드 → 화면
        self.run_thread = None
        self.projects = []
        self.shown_task = None           # 오른쪽에 보여 주는 작업 ID
        self.shown_seq = 0               # 로그를 어디까지 보여 줬는지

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
        self.notebook = right
        main.add(right, weight=3)

        # 아래: 버튼과 상태 표시줄
        bottom = ttk.Frame(self.root)
        bottom.pack(fill=tk.X, padx=6, pady=(0, 6))
        for text, cmd in (("작업 추가", self.on_add_task), ("실행", self.on_run),
                          ("취소", self.on_cancel), ("병합", self.on_merge)):
            ttk.Button(bottom, text=text, command=cmd).pack(side=tk.LEFT, padx=(0, 4))
        ttk.Label(bottom, text="동시 실행:").pack(side=tk.LEFT, padx=(12, 2))
        self.parallel = tk.IntVar(value=2)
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
        for t in tasks:
            values = (task_label(t["id"]), t["title"], t["agent"],
                      STATUS_LABELS.get(t["status"], t["status"]), t["branch"] or "-")
            iid = str(t["id"])
            if self.tree.exists(iid):
                self.tree.item(iid, values=values, tags=(t["status"],))
            else:
                self.tree.insert("", tk.END, iid=iid, values=values, tags=(t["status"],))
        if keep and self.tree.exists(str(keep)):
            self.tree.selection_set(str(keep))
        elif self.shown_task and not self.tree.exists(str(self.shown_task)):
            self.show_task(None)
        running = sum(1 for t in tasks if t["status"] == "running")
        busy = self.run_thread is not None and self.run_thread.is_alive()
        self.status_var.set(f"실행 중 {running}개" if running or busy else "준비")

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
            tag = r["stream"] if r["stream"] in ("stderr", "system") else None
            self.log_text.insert(tk.END, r["line"] + "\n", tag or ())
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
        chunks = []
        for line in diff.splitlines(keepends=True):
            tag = None
            if line.startswith("+") and not line.startswith("+++"):
                tag = "add"
            elif line.startswith("-") and not line.startswith("---"):
                tag = "del"
            elif line.startswith("@@"):
                tag = "hunk"
            chunks.append((line, tag))
        self._set_text(self.diff_text, chunks or [("변경된 파일이 없습니다.\n", None)])

    # ---------- 백그라운드 → 화면 ----------

    def _poll(self):
        changed = False
        try:
            while True:
                kind, task_id, data = self.events.get_nowait()
                if kind == "log":
                    if task_id == self.shown_task:
                        self.append_new_logs()
                elif kind == "status":
                    changed = True
                    if task_id == self.shown_task and data in ("done", "failed", "cancelled"):
                        self.show_diff(task_id)
                elif kind == "finished":
                    changed = True
                elif kind == "error":
                    messagebox.showerror("AgentDock Mini", data)
                elif kind == "info":
                    messagebox.showinfo("AgentDock Mini", data)
                elif kind == "overlap":
                    self._show_overlap(data)
                elif kind == "merged":
                    changed = True
                    self.show_diff(self.shown_task)
        except queue.Empty:
            pass
        if changed:
            self.refresh_tasks()
        self.root.after(POLL_MS, self._poll)

    def _periodic_refresh(self):
        self.refresh_tasks()
        self.append_new_logs()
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

    # ---------- 버튼 ----------

    def on_add_project(self):
        path = filedialog.askdirectory(title="프로젝트 폴더 선택", mustexist=True)
        if not path:
            return
        name = simpledialog.askstring("프로젝트 추가", "프로젝트 이름:",
                                      initialvalue=path.rstrip("/").split("/")[-1], parent=self.root)
        if not name:
            return
        allow_init = False
        if gitops.repo_root(path) is None or not gitops.has_commit(path):
            allow_init = messagebox.askyesno(
                "Git 저장소 만들기",
                f"{path}\n\n이 폴더는 Git 저장소가 아니거나 커밋이 없습니다.\n"
                "git init 과 첫 커밋을 만들까요?\n(.gitignore 가 없으면 기본값으로 만듭니다)")
            if not allow_init:
                return
        try:
            p = add_project(self.db, name.strip(), path, allow_init=allow_init)
        except USER_ERRORS as e:
            messagebox.showerror("프로젝트 추가 실패", str(e))
            return
        self.refresh_projects(select_id=p["id"])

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
        project = self.selected_project()
        scheduler = Scheduler(self.db, parallel=self.parallel.get(),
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
        if task["status"] != "done":
            messagebox.showwarning("병합", f"{josa(task_label(tid), '은', '는')} 완료 상태가 아닙니다.")
            return
        try:
            files, _ = task_changes(self.db, tid)
        except USER_ERRORS as e:
            messagebox.showerror("병합", str(e))
            return
        listing = "\n".join(f"  {f}" for f in files[:15]) or "  (변경 없음)"
        if len(files) > 15:
            listing += f"\n  ... 외 {len(files) - 15}개"
        if not messagebox.askyesno("병합 승인", f"{task_label(tid)} {task['title']}\n\n변경 파일:\n{listing}\n\n"
                                   "원본 저장소에 병합할까요?"):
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
        s = result["summary"]
        chunks = [(f"검사한 작업: {', '.join(result['tasks']) or '없음'}\n"
                   f"변경 파일 {s['files']}개, 겹치는 파일 {s['conflicts']}개\n\n", None)]
        if not result["warnings"]:
            chunks.append(("겹치는 파일이 없습니다. 어떤 순서로 병합해도 됩니다.\n", None))
        for w in result["warnings"]:
            chunks.append(("⚠ " + w + "\n", "warn"))
        self._set_text(self.overlap_text, chunks)

    def on_close(self):
        running = self.db.list_tasks(status="running")
        if running and self.run_thread and self.run_thread.is_alive():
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
        self.agent_var = tk.StringVar(value="mock")
        ttk.Combobox(frm, textvariable=self.agent_var, values=AGENTS,
                     state="readonly", width=10).grid(row=1, column=1, sticky=tk.W, pady=2)

        ttk.Label(frm, text="프롬프트/명령").grid(row=2, column=0, sticky=tk.NW)
        self.input_text = tk.Text(frm, height=5, width=50)
        self.input_text.grid(row=2, column=1, sticky=tk.EW, pady=2)

        ttk.Label(frm, text="시간 제한(초)").grid(row=3, column=0, sticky=tk.W)
        self.timeout_var = tk.StringVar(value=str(DEFAULT_TIMEOUT))
        ttk.Entry(frm, textvariable=self.timeout_var, width=8).grid(row=3, column=1, sticky=tk.W, pady=2)

        ttk.Label(frm, foreground="#6b7280",
                  text="mock: 프롬프트에 파일 경로(예: app.py)를 쓰면 그 파일을 고칩니다. "
                       "shell: 명령을 그대로 실행합니다.").grid(row=4, column=0, columnspan=2, sticky=tk.W)

        btns = ttk.Frame(frm)
        btns.grid(row=5, column=0, columnspan=2, sticky=tk.E, pady=(8, 0))
        ttk.Button(btns, text="추가", command=self.submit).pack(side=tk.LEFT, padx=4)
        ttk.Button(btns, text="닫기", command=self.destroy).pack(side=tk.LEFT)

        title_entry.focus_set()
        self.grab_set()

    def submit(self):
        title = self.title_var.get().strip()
        text = self.input_text.get("1.0", tk.END).strip()
        if not title or not text:
            messagebox.showwarning("작업 추가", "제목과 프롬프트/명령을 입력하세요.", parent=self)
            return
        try:
            timeout = float(self.timeout_var.get())
        except ValueError:
            messagebox.showwarning("작업 추가", "시간 제한은 숫자로 입력하세요.", parent=self)
            return
        if self.on_ok(self.project, title, self.agent_var.get(), text, timeout):
            self.destroy()


def main(db):
    try:
        root = tk.Tk()
    except tk.TclError as e:
        raise ActionError(f"창을 열 수 없습니다({e}). WSL 에서는 WSLg(Windows 11) 또는 X 서버가 필요합니다.")
    App(root, db)
    root.mainloop()
