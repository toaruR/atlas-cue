import { invoke } from '@tauri-apps/api/core';
import { type FormEvent, type ReactNode, useEffect, useRef, useState } from 'react';
import { Icon } from './Icon';
import { TaskEditor, TaskSummary } from './RemainingTasks';
import { rankedTasks } from './taskList';
import { TaskReviewPanel, candidateCount, editableTasks } from './TaskReview';
import { emptyDraft, type Creation, type Dashboard, type Project, type ProjectDraft, type ProjectStatus, type ScanReport, type SetupCommand, type SetupSelection, type SetupStep, type Source } from './types';
import brand from './brand.png';

const initial: Dashboard = {
  projects: [], setupCommands: [], scanRoot: null, lastScan: null, lookbackDays: 7, exportFailed: false,
};
const sourceLabels: Record<Source, string> = {
  codex: 'Codex', claude: 'Claude Code', agy: 'Antigravity', cursor: 'Cursor',
};
const projectStatuses: { value: ProjectStatus; label: string; order: number }[] = [
  { value: 'not_started', label: '未着手', order: 1 },
  { value: 'in_progress', label: '進行中', order: 0 },
  { value: 'waiting', label: '対応待ち', order: 2 },
  { value: 'on_hold', label: '保留', order: 3 },
  { value: 'completed', label: '完了', order: 5 },
];
const statusLabel = (status: ProjectStatus | null) =>
  projectStatuses.find(item => item.value === status)?.label ?? '未設定';
const statusOrder = (status: ProjectStatus | null) =>
  projectStatuses.find(item => item.value === status)?.order ?? 4;
const date = new Intl.DateTimeFormat('ja-JP', { year: 'numeric', month: '2-digit', day: '2-digit' });
const dateTime = new Intl.DateTimeFormat('ja-JP', {
  month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit',
});
const names = new Intl.Collator('ja', { numeric: true, sensitivity: 'base' });

type Filter = 'all' | Source | 'manual';
type Sort = 'updated' | 'activity' | 'name' | 'status' | 'priority' | 'priorityDesc';
type StatusKey = 'unset' | ProjectStatus;
/** 空配列はすべてのステータスを表す。 */
type StatusFilter = StatusKey[];
type ViewState = { filter: Filter; statusFilter: StatusFilter; query: string; sort: Sort };

const VIEW_KEY = 'atlas-cue.view';
const defaultView: ViewState = { filter: 'all', statusFilter: [], query: '', sort: 'updated' };

/** 前回終了時の絞り込み・検索・並び順を読み込む。値が壊れていれば既定値に戻す。 */
function loadView(): ViewState {
  try {
    const saved: Partial<Record<keyof ViewState, unknown>> = JSON.parse(localStorage.getItem(VIEW_KEY) ?? '{}');
    const statuses: unknown[] = ['unset', ...projectStatuses.map(item => item.value)];
    // 旧形式(単一の文字列)も読み込む。
    const savedStatuses: unknown[] = Array.isArray(saved.statusFilter) ? saved.statusFilter : [saved.statusFilter];
    return {
      filter: filters.some(item => item.id === saved.filter) ? saved.filter as Filter : defaultView.filter,
      statusFilter: statuses.filter(status => savedStatuses.includes(status)) as StatusFilter,
      query: typeof saved.query === 'string' ? saved.query : defaultView.query,
      sort: ['updated', 'activity', 'name', 'status', 'priority', 'priorityDesc'].includes(saved.sort as string) ? saved.sort as Sort : defaultView.sort,
    };
  } catch {
    return defaultView;
  }
}

type ModalState = { kind: 'new' | 'settings' | 'commands' } | { kind: 'edit'; project: Project; review?: boolean } | { kind: 'export'; path: string };

const filters: { id: Filter; label: string; icon: 'grid' | Source | 'edit' }[] = [
  { id: 'all', label: 'すべてのプロジェクト', icon: 'grid' },
  ...(Object.keys(sourceLabels) as Source[]).map(id => ({ id, label: sourceLabels[id], icon: id })),
  { id: 'manual', label: '検出元なし', icon: 'edit' },
];

function SourceBadge({ source }: { source: Source }) {
  return <span className={'source-badge ' + source}><Icon name={source} size={13} />{sourceLabels[source]}</span>;
}

function filterMatches(project: Project, filter: Filter) {
  if (filter === 'all') return true;
  if (filter === 'manual') return project.sources.length === 0;
  return project.sources.includes(filter);
}

function normalizeSearch(value: string) {
  return value.normalize('NFKC').toLocaleLowerCase('ja');
}

function sortProjects(a: Project, b: Project, sort: Sort) {
  if ((sort === 'priority' || sort === 'priorityDesc') && a.priority !== b.priority) {
    if (a.priority === null) return 1;
    if (b.priority === null) return -1;
    return sort === 'priority' ? a.priority - b.priority : b.priority - a.priority;
  }
  const order = sort === 'updated' ? b.updatedAt - a.updatedAt
    : sort === 'activity' ? (b.lastActivity ?? 0) - (a.lastActivity ?? 0)
    : sort === 'status' ? statusOrder(a.status) - statusOrder(b.status) : 0;
  return order || names.compare(a.name, b.name) || a.id.localeCompare(b.id);
}

function initials(name: string) {
  const words = name.split(/[\s._-]+/u).filter(Boolean);
  return words.length > 1
    ? words.slice(0, 2).map(word => Array.from(word)[0]).join('').toUpperCase()
    : Array.from(words[0] ?? name).slice(0, 2).join('').toUpperCase();
}

function Modal({ title, children, close, busy = false, closeOnBackdrop = false }: {
  title: string; children: ReactNode; close: () => void; busy?: boolean; closeOnBackdrop?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { ref.current?.showModal(); }, []);
  return <dialog ref={ref} className="modal" aria-labelledby="dialog-title"
    closedby={closeOnBackdrop ? (busy ? 'none' : 'any') : undefined} onCancel={event => {
      event.preventDefault();
      if (!busy) close();
    }}>
    <div className="modal-heading">
      <h2 id="dialog-title">{title}</h2>
      <button type="button" className="icon-button" onClick={close} disabled={busy} aria-label="閉じる">
        <Icon name="close" size={21} />
      </button>
    </div>
    {children}
  </dialog>;
}

const detailFields = [
  ['purpose', '目的', 'なぜ取り組むか'],
  ['goal', '目標', '何をもって達成とするか'],
  ['progress', '現在地', '完了したことや残っている課題'],
  ['nextStep', '次の一手', '次に着手すること'],
  ['links', 'リソース・成果物', 'URL やファイルパスを1行ずつ'],
] as const;

const stepLabels: Record<SetupStep['status'], string> = {
  succeeded: '完了', already_present: '設定済み', failed: '失敗', pending: '未実行',
};

function ProjectEditor({ project, commands, close, onSaved, onDeleted, review, onReviewed }: {
  project?: Project; commands: SetupCommand[]; close: () => void; onSaved: (keepOpen?: boolean) => Promise<void>;
  review?: boolean; onReviewed: (updated: Project) => void;
  onDeleted: (id: string) => Promise<void>;
}) {
  const [draft, setDraft] = useState<ProjectDraft>(() => project
    ? { name: project.name, path: project.path, status: project.status, priority: project.priority, purpose: project.purpose, goal: project.goal,
      progress: project.progress, nextStep: project.nextStep, remainingTasks: editableTasks(project), links: project.links }
    : { ...emptyDraft });
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [selection, setSelection] = useState<SetupSelection>({ initializeGit: false, commandIds: [] });
  const [report, setReport] = useState<Creation | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const hasFolder = Boolean(draft.path.trim());
  const runSetup = hasFolder && (selection.initializeGit || selection.commandIds.length > 0);
  const unfinished = report?.steps.filter(step => step.status === 'failed' || step.status === 'pending') ?? [];

  async function save(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError('');
    try {
      if (report) {
        const steps = await invoke<SetupStep[]>('retry_project_setup', {
          projectId: report.projectId,
          folder: draft.path,
          selection: {
            initializeGit: unfinished.some(step => step.commandId === null),
            commandIds: unfinished.flatMap(step => step.commandId ? [step.commandId] : []),
          },
        });
        setReport({ ...report, steps: report.steps.map(step => steps.find(next => next.commandId === step.commandId) ?? step) });
        return;
      }
      if (project) {
        const remainingTasks = draft.remainingTasks.map(({ title, priority, importance }) => ({ title, priority, importance }));
        await invoke<string>('save_project', {
          id: project.id, draft: { ...draft, remainingTasks }, expectedUpdatedAt: project.updatedAt,
          taskIds: draft.remainingTasks.map(task => task.taskId ?? null),
        });
      } else {
        const result = await invoke<Creation>('create_project', {
          draft, selection: hasFolder ? selection : { initializeGit: false, commandIds: [] },
        });
        if (result.steps.length) {
          setReport(result);
          await onSaved(true);
          return;
        }
      }
      await onSaved();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  if (project && confirmDelete) {
    const cancel = () => { setConfirmDelete(false); setError(''); };
    const remove = async () => {
      setBusy(true);
      setError('');
      try {
        await invoke('delete_project', { id: project.id, expectedUpdatedAt: project.updatedAt });
        await onDeleted(project.id);
      } catch (failure) {
        setError(String(failure));
      } finally {
        setBusy(false);
      }
    };
    return <Modal key="delete" title="台帳から削除しますか？" close={cancel} busy={busy} closeOnBackdrop>
      <div className="modal-body delete-project">
        <div className="delete-target"><strong>{project.name}</strong><span>{project.path}</span></div>
        <p><strong>元のフォルダー、ソースコード、Git 履歴は残ります。</strong></p>
        <p>台帳の記録、残タスク、完了履歴、引き継ぎは削除され、元に戻せません。</p>
        <p>このフォルダーは自動登録の対象から外れます。「新規追加」で再登録できます。</p>
        {error && <div className="form-error" role="alert">{error}</div>}
      </div>
      <div className="modal-actions">
        <button type="button" className="button secondary" onClick={cancel} disabled={busy}>キャンセル</button>
        <button type="button" className="button danger" onClick={() => void remove()} disabled={busy}>
          {busy ? '削除中…' : '台帳から削除'}
        </button>
      </div>
    </Modal>;
  }

  return <Modal title={report ? '登録と連動処理の結果' : project ? 'プロジェクトの詳細' : 'プロジェクトを追加'}
    close={close} busy={busy} closeOnBackdrop={Boolean(project)}>
    <form onSubmit={event => void save(event)}>
      {report ? <div className="modal-body">
        <p className="modal-note"><strong>{draft.name}</strong> を台帳に登録しました。</p>
        <ul className="setup-results" aria-live="polite">
          {report.steps.map(step => <li key={step.commandId ?? 'git'}>
            <span>{step.label}</span>
            <span className={'step-status ' + step.status}>{stepLabels[step.status]}</span>
            {step.detail && <details className="step-detail" open>
              <summary>実行ログ</summary><pre>{step.detail}</pre>
            </details>}
          </li>)}
        </ul>
        {error && <div className="form-error" role="alert">{error}</div>}
      </div> : <div className="modal-body form-grid">
        {project && <div className="editor-meta">
          <span>{project.sources.length ? project.sources.map(source => <SourceBadge key={source} source={source} />)
            : <span className="source-badge manual">検出元なし</span>}</span>
          <span>最終活動 {project.lastActivity ? dateTime.format(project.lastActivity) : '—'}</span>
        </div>}
        <label className="field full-field">プロジェクト名
          <input autoFocus value={draft.name} required placeholder="例　atlas-cue" disabled={busy}
            onChange={event => setDraft({ ...draft, name: event.target.value })} />
        </label>
        <label className="field">ステータス
          <select value={draft.status ?? ''} disabled={busy}
            onChange={event => setDraft({ ...draft, status: (event.target.value || null) as ProjectDraft['status'] })}>
            <option value="">未設定</option>
            {projectStatuses.map(item => <option key={item.value} value={item.value}>{item.label}</option>)}
          </select>
        </label>
        <label className="field">プロジェクトの優先順位 <span className="optional">1が最優先</span>
          <input type="number" min={1} max={65535} step={1} placeholder="未設定" value={draft.priority ?? ''} disabled={busy}
            onChange={event => setDraft({ ...draft, priority: event.target.value === '' ? null : event.target.valueAsNumber })} />
        </label>
        <label className="field full-field">フォルダー
          <input value={draft.path} required placeholder={'D:\\vagrant\\atlas-cue'} disabled={busy}
            onChange={event => setDraft({ ...draft, path: event.target.value })} />
        </label>
        {!project && <fieldset className="setup-options full-field" disabled={!hasFolder || busy}>
          <legend>追加時の連動処理</legend>
          <label className="setup-option">
            <input type="checkbox" checked={hasFolder && selection.initializeGit} onChange={event =>
              setSelection({ ...selection, initializeGit: event.target.checked })} />
            <span>Git リポジトリがなければ初期化する</span>
          </label>
          {commands.map(command => <label className="setup-option" key={command.id}>
            <input type="checkbox" checked={hasFolder && selection.commandIds.includes(command.id)}
              onChange={event => setSelection({ ...selection, commandIds: event.target.checked
                ? [...selection.commandIds, command.id] : selection.commandIds.filter(id => id !== command.id) })} />
            <span>{command.label}</span>
          </label>)}
          {!hasFolder && <p className="field-hint">フォルダーを指定すると選択できます。</p>}
          {hasFolder && !commands.length && <p className="field-hint">サイドバーの「連動コマンドの設定」からコマンドを登録できます。</p>}
        </fieldset>}
        {detailFields.map(([key, label, placeholder]) => <label className={'field ' + (key === 'links' ? 'full-field' : '')} key={key}>
          {label}
          {key !== 'links' && project?.contextSources?.[key] && draft[key] === project[key] &&
            <span className="optional" title={project.contextSources[key]?.sources.join('\n')}>AI 補完</span>}
          <textarea value={draft[key]} placeholder={placeholder} rows={2} disabled={busy}
            onChange={event => setDraft({ ...draft, [key]: event.target.value })} />
        </label>)}
        {project && <TaskReviewPanel project={project} jump={review} busy={busy} setBusy={setBusy}
          dirty={draft.path !== project.path || JSON.stringify(draft.remainingTasks) !== JSON.stringify(editableTasks(project))}
          onChange={updated => {
            setDraft(previous => ({ ...previous, remainingTasks: editableTasks(updated) }));
            onReviewed(updated);
          }} />}
        <TaskEditor tasks={draft.remainingTasks} busy={busy} onChange={remainingTasks => setDraft({ ...draft, remainingTasks })} />
        {error && <div className="form-error" role="alert">{error}</div>}
      </div>}
      <div className="modal-actions">
        {project && <button type="button" className="button delete-link" disabled={busy}
          onClick={() => { setError(''); setConfirmDelete(true); }}>
          <Icon name="trash" size={16} />台帳から削除
        </button>}
        <button type="button" className="button secondary" onClick={close} disabled={busy}>{report ? '閉じる' : 'キャンセル'}</button>
        {(!report || unfinished.length > 0) && <button type="submit" className="button primary" disabled={busy || !draft.name.trim() || !hasFolder}>
          {busy ? (runSetup ? '実行中…' : '保存中…') : report ? '未完了を再試行' : !project && runSetup ? '保存して実行' : '保存'}
        </button>}
      </div>
    </form>
  </Modal>;
}

function SetupCommandEditor({ commands, close, onSaved }: {
  commands: SetupCommand[]; close: () => void; onSaved: () => Promise<void>;
}) {
  const [draft, setDraft] = useState(() => commands.map(command => ({ ...command, argumentsText: command.args.join('\n') })));
  const [selected, setSelected] = useState<string | null>(commands[0]?.id ?? null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const command = draft.find(item => item.id === selected);
  const suspicious = draft.filter(item => suspiciousArguments(item.argumentsText).length > 0);
  const needsConfirm = suspicious.length > 0 && !confirmed;

  function add() {
    const id = crypto.randomUUID();
    setDraft([...draft, { id, label: '', program: '', workingDirectory: '', args: [], argumentsText: '{projectDir}' }]);
    setSelected(id);
  }

  function remove() {
    const remaining = draft.filter(item => item.id !== selected);
    setDraft(remaining);
    setSelected(remaining[0]?.id ?? null);
  }

  function update(field: 'label' | 'program' | 'workingDirectory' | 'argumentsText', value: string) {
    setDraft(draft.map(item => item.id === selected ? { ...item, [field]: value } : item));
    if (field === 'argumentsText') setConfirmed(false);
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (needsConfirm) {
      setConfirmed(true);
      setSelected(suspicious[0].id);
      return;
    }
    setBusy(true);
    setError('');
    try {
      await invoke('set_setup_commands', {
        commands: draft.map(({ argumentsText, ...item }) => ({
          ...item, args: argumentsText.split(/\r?\n/u).filter(argument => argument.trim().length > 0),
        })),
      });
      await onSaved();
    } catch (failure) {
      setError(String(failure));
      setBusy(false);
    }
  }

  return <Modal title="連動コマンドの設定" close={close} busy={busy}>
    <form onSubmit={event => void save(event)}>
      <div className="modal-body">
        <p className="modal-note">登録したコマンドを新規追加画面で選択できます。複数選んだ場合はこの一覧の順に実行します。</p>
        <div className="command-select">
          <label className="field">登録済みコマンド
            <select value={selected ?? ''} disabled={busy || !draft.length} onChange={event => setSelected(event.target.value)}>
              {!draft.length && <option value="">登録なし</option>}
              {draft.map((item, index) => <option key={item.id} value={item.id}>{index + 1}. {item.label || '名称未入力'}</option>)}
            </select>
          </label>
          <button type="button" className="button secondary" onClick={add} disabled={busy}><Icon name="plus" size={16} />コマンド追加</button>
          {command && <button type="button" className="button secondary" onClick={remove} disabled={busy}>削除</button>}
        </div>
        {command && <div className="form-grid command-fields">
          <label className="field">名前
            <input value={command.label} onChange={event => update('label', event.target.value)} disabled={busy} placeholder="例　ツールキットの導入" />
          </label>
          <label className="field">実行ファイル
            <input value={command.program} onChange={event => update('program', event.target.value)} disabled={busy} placeholder="python" />
          </label>
          <label className="field full-field">作業フォルダー <span className="optional">任意</span>
            <input value={command.workingDirectory} onChange={event => update('workingDirectory', event.target.value)}
              disabled={busy} placeholder={'C:\\tools\\my-kit'} />
            <span className="field-hint">空欄の場合は追加フォルダーで実行します。</span>
          </label>
          <label className="field full-field">引数 <span className="optional">1行に1つ</span>
            <textarea value={command.argumentsText} onChange={event => update('argumentsText', event.target.value)}
              disabled={busy} rows={4} spellCheck={false} placeholder={'install.py\n{projectDir}'} />
            <span className="field-hint"><code>{'{projectDir}'}</code> は追加フォルダーのパスに置き換わります。空白を含む引数も引用符なしで入力できます。</span>
          </label>
        </div>}
        {confirmed && suspicious.length > 0 && <div className="form-error" role="alert">
          次の行は複数の引数を1行にまとめているように見えます。各行がそのまま1つの引数として渡されるため、分ける場合は改行してください。このままでよければもう一度「設定を保存」を押してください。
          <ul>{suspicious.flatMap(item => suspiciousArguments(item.argumentsText)
            .map(line => <li key={item.id + line}>{item.label || '名称未入力'}: <code>{line}</code></li>))}</ul>
        </div>}
        {error && <div className="form-error" role="alert">{error}</div>}
      </div>
      <div className="modal-actions">
        <button type="button" className="button secondary" disabled={busy} onClick={close}>キャンセル</button>
        <button type="submit" className="button primary" disabled={busy || draft.some(item => !item.label.trim() || !item.program.trim())}>
          {busy ? '保存中…' : '設定を保存'}
        </button>
      </div>
    </form>
  </Modal>;
}

/** 空白の後にオプションや {projectDir} が続く行は、複数の引数を1行に書いた可能性が高い。 */
function suspiciousArguments(text: string): string[] {
  return text.split(/\r?\n/u).map(line => line.trim())
    .filter(line => /\s(?:--?[A-Za-z]|\{projectDir\})/u.test(line));
}

function ScopeEditor({ root, days, close, onSaved }: {
  root: string | null; days: number; close: () => void; onSaved: () => Promise<void>;
}) {
  const [path, setPath] = useState(root ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  async function save(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError('');
    try {
      await invoke('set_scan_root', { path });
    } catch (failure) {
      setError(String(failure));
      setBusy(false);
      return;
    }
    await onSaved();
  }
  return <Modal title="自動登録の設定" close={close} busy={busy}>
    <form onSubmit={event => void save(event)}>
      <div className="modal-body">
        <p className="modal-note">{Object.values(sourceLabels).join('、')} の直近 {days} 日分のローカル履歴から、自身または直下に Git リポジトリがあるフォルダーを登録します。</p>
        <label className="field">検出範囲 <span className="optional">任意</span>
          <input autoFocus value={path} placeholder={'D:\\vagrant'} disabled={busy}
            onChange={event => setPath(event.target.value)} />
        </label>
        <p className="field-hint">空欄では、履歴から見つかったすべてのフォルダーが対象です。</p>
        {error && <div className="form-error" role="alert">{error}</div>}
      </div>
      <div className="modal-actions">
        <button type="button" className="button secondary" onClick={close} disabled={busy}>キャンセル</button>
        <button type="submit" className="button primary" disabled={busy}>保存してスキャン</button>
      </div>
    </form>
  </Modal>;
}

function TaskList({ rows, openProject }: {
  rows: ReturnType<typeof rankedTasks>;
  openProject: (id: string, review?: boolean) => void;
}) {
  return <table className="projects task-list">
    <thead><tr>
      <th>残タスク</th><th className="task-owner">プロジェクト名</th>
      <th className="task-ranks">優先順位<br />プロジェクト × タスク</th>
      <th className="task-score" aria-sort="ascending">スコア ↑</th>
      <th aria-label="詳細" />
    </tr></thead>
    <tbody>{rows.map(({ project, task, review, score }) =>
      <tr key={project.id + ':' + review.id} onClick={() => openProject(project.id)}>
        <td><div className="project-text">
          <button className="project-name" type="button">{task.title}</button>
          {review.candidate && <button className="review-badge" type="button"
            onClick={event => { event.stopPropagation(); openProject(project.id, true); }}>
            <Icon name="check" size={14} />完了候補
          </button>}
        </div></td>
        <td className="task-owner" title={project.path}>{project.name}</td>
        <td className="task-ranks">{project.priority ?? '未設定'} × {task.priority ?? '未設定'}</td>
        <td className="task-score" title={`プロジェクト ${project.priority ?? '未設定'} × タスク ${task.priority ?? '未設定'}`}>{score === null
          ? <span className="priority-unset">未設定</span>
          : <span className="project-priority">{score}</span>}</td>
        <td className="table-arrow"><Icon name="right" size={16} /></td>
      </tr>)}</tbody>
  </table>;
}

export function App() {
  const [data, setData] = useState<Dashboard>(initial);
  const [loading, setLoading] = useState(true);
  const [scanning, setScanning] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [view] = useState(loadView);
  const [taskView, setTaskView] = useState(false);
  const [filter, setFilter] = useState<Filter>(view.filter);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>(view.statusFilter);
  const [query, setQuery] = useState(view.query);
  const [sort, setSort] = useState<Sort>(view.sort);
  const [modal, setModal] = useState<ModalState | null>(null);
  const [notice, setNotice] = useState<{ text: string; error?: boolean } | null>(null);
  const [copied, setCopied] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const refreshId = useRef(0);
  const isScanning = useRef(false);

  async function refresh() {
    const request = ++refreshId.current;
    const next = await invoke<Dashboard>('dashboard');
    if (request === refreshId.current) setData(next);
    return next;
  }

  function showError(error: unknown) {
    setNotice({ text: String(error), error: true });
  }

  async function openProject(id: string, review = false) {
    try {
      const project = (await refresh()).projects.find(entry => entry.id === id);
      if (project) setModal({ kind: 'edit', project, review });
    } catch (error) {
      showError(error);
    }
  }

  async function scan(initialScan = false) {
    if (isScanning.current) return;
    isScanning.current = true;
    setScanning(true);
    if (!initialScan) setNotice(null);
    try {
      const result = await invoke<ScanReport>('scan_projects');
      await refresh();
      if (!initialScan || result.added || result.unavailableSources) {
        const suffix = result.unavailableSources ? ' · 読み込めなかった検出元 ' + result.unavailableSources + ' 件' : '';
        setNotice({ text: '検出 ' + result.detected + ' 件 · 新規登録 ' + result.added + ' 件' + suffix });
      }
    } catch (error) {
      showError(error);
    } finally {
      isScanning.current = false;
      setScanning(false);
    }
  }

  useEffect(() => {
    void refresh().then(() => {
      setLoading(false);
      return scan(true);
    }).catch(error => {
      setLoading(false);
      showError(error);
    });
  }, []);

  // Other SQLite connections (including MCP) can submit candidates while the app is open.
  const ledgerVersion = useRef<number | null>(null);
  useEffect(() => {
    if (modal) return;
    let stopped = false;
    async function check() {
      if (document.hidden) return;
      try {
        const version = await invoke<number>('ledger_version');
        if (stopped || ledgerVersion.current === version) return;
        if (ledgerVersion.current !== null) await refresh();
        ledgerVersion.current = version;
      } catch (error) { if (!stopped) showError(error); }
    }
    void check();
    const timer = window.setInterval(check, 4000);
    window.addEventListener('focus', check);
    return () => {
      stopped = true;
      clearInterval(timer);
      window.removeEventListener('focus', check);
    };
  }, [modal]);

  useEffect(() => {
    try {
      localStorage.setItem(VIEW_KEY, JSON.stringify({ filter, statusFilter, query, sort } satisfies ViewState));
    } catch { /* 保存できなくても表示は続ける */ }
  }, [filter, statusFilter, query, sort]);

  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey || modal) return;
      if (event.target instanceof HTMLElement && event.target.closest('input, textarea, select, [contenteditable]')) return;
      event.preventDefault();
      searchRef.current?.focus();
    };
    window.addEventListener('keydown', keydown);
    return () => window.removeEventListener('keydown', keydown);
  }, [modal]);

  async function exportProjects() {
    setExporting(true);
    setCopied(false);
    try {
      const path = await invoke<string>('export_projects');
      setModal({ kind: 'export', path });
    } catch (error) {
      showError(error);
    } finally {
      setExporting(false);
      await refresh().catch(showError);
    }
  }

  const navigation = filters.map(item => taskView && item.id === 'all' ? { ...item, label: 'すべてのタスク' } : item);
  const counts = Object.fromEntries(navigation.map(item => [
    item.id, data.projects.filter(project => filterMatches(project, item.id))
      .reduce((count, project) => count + (taskView ? project.remainingTasks.length : 1), 0),
  ])) as Record<Filter, number>;
  const keywords = normalizeSearch(query.trim()).split(/\s+/u).filter(Boolean);
  function matches(fields: string[]) {
    if (!keywords.length) return true;
    const haystack = normalizeSearch(fields.join('\n'));
    return keywords.every(keyword => haystack.includes(keyword));
  }
  const filtered = data.projects.filter(project => filterMatches(project, filter)
    && (!statusFilter.length || statusFilter.includes(project.status ?? 'unset')));
  const tasks = taskView ? rankedTasks(filtered).filter(({ project, task }) =>
    matches([project.name, project.path, task.title])) : [];
  const visible = taskView ? [] : filtered.filter(project =>
    matches([project.name, project.path, project.purpose, project.goal,
      project.progress, project.nextStep, project.links, statusLabel(project.status),
      ...project.remainingTasks.map(task => task.title),
      ...project.sources.map(source => sourceLabels[source])])).sort((a, b) => sortProjects(a, b, sort));
  const resultTitle = navigation.find(item => item.id === filter)!.label;
  const resultCount = taskView ? tasks.length : visible.length;
  const searchLabel = taskView ? 'タスクを検索' : 'プロジェクトを検索';
  const close = () => setModal(null);

  return <div className="app-shell">
    <aside className="sidebar">
      <div className="brand"><img src={brand} alt="" width="28" height="28" /><span>atlas-cue</span></div>
      <nav className="navigation" aria-label={taskView ? 'タスクを絞り込む' : 'プロジェクトを絞り込む'}>
        {navigation.map(item => <button className={'nav-item ' + (filter === item.id ? 'selected' : '')}
          key={item.id} type="button" onClick={() => setFilter(item.id)} aria-pressed={filter === item.id} title={item.label}>
          <Icon name={item.icon} size={17} /><span>{item.label}</span><span className="nav-count">{counts[item.id]}</span>
        </button>)}
      </nav>
      <div className="sidebar-bottom">
        <button className="nav-item" type="button" onClick={() => setModal({ kind: 'settings' })} disabled={scanning} title="自動登録の設定">
          <Icon name="sliders" size={17} /><span>自動登録の設定</span>
        </button>
        <button className="nav-item" type="button" onClick={() => setModal({ kind: 'commands' })} disabled={loading} title="連動コマンドの設定">
          <Icon name="codex" size={17} /><span>連動コマンドの設定</span>
        </button>
        <button className="nav-item" type="button" onClick={() => void exportProjects()} disabled={exporting || loading} title="JSON 書き出し">
          <Icon name="download" size={17} /><span>JSON 書き出し</span>
        </button>
        <div className="sidebar-status"><span className="status-dot" />ローカル台帳</div>
      </div>
    </aside>

    <main className="workspace">
      <div className="workspace-inner">
        <div className="list-switch" role="group" aria-label="一覧の切り替え">
          <button type="button" aria-pressed={!taskView} onClick={() => setTaskView(false)}>プロジェクト一覧</button>
          <button type="button" aria-pressed={taskView} onClick={() => setTaskView(true)}>タスク一覧</button>
        </div>
        <section className="registry" aria-labelledby="result-heading">
          <div className="registry-header">
            <div className="result-title"><h2 id="result-heading">{resultTitle}</h2><span>{resultCount}</span></div>
            <div className="registry-tools">
              <label className="search-box">
                <Icon name="search" size={17} />
                <input ref={searchRef} type="search" aria-label={searchLabel} placeholder={searchLabel}
                  value={query} onChange={event => setQuery(event.target.value)} />
                {!query && <kbd>/</kbd>}
              </label>
              <StatusPicker value={statusFilter} onChange={setStatusFilter} />
              {!taskView && <label className="sort-box">
                <select aria-label="並び替え" value={sort} onChange={event => setSort(event.target.value as Sort)}>
                  <option value="updated">台帳の更新順</option><option value="activity">最終活動順</option><option value="name">名前順</option>
                  <option value="status">ステータス順</option>
                  <option value="priority">優先順位 ↑</option>
                  <option value="priorityDesc">優先順位 ↓</option>
                </select><Icon name="down" size={14} />
              </label>}
              <button className="button secondary square-button" onClick={() => void scan()} disabled={scanning || loading}
                title={scanning ? 'スキャン中…' : '再スキャン'} aria-label={scanning ? 'スキャン中' : '再スキャン'}>
                <span className={scanning ? 'spin' : ''}><Icon name="refresh" size={16} /></span>
              </button>
              {!taskView && <button className="button primary" onClick={() => setModal({ kind: 'new' })}>
                <Icon name="plus" size={17} />新規追加
              </button>}
            </div>
          </div>

          {tasks.length > 0 ? <TaskList rows={tasks} openProject={openProject} />
            : visible.length > 0 ? <table className="projects">
            <thead><tr>
              <th>プロジェクト名</th>
              <th className="priority-column" scope="col"
                aria-sort={sort === 'priority' ? 'ascending' : sort === 'priorityDesc' ? 'descending' : 'none'}>
                <button type="button" className="priority-sort"
                  title={sort === 'priority' ? '優先順位の降順に並べ替え' : '優先順位の昇順に並べ替え（1が最優先）'}
                  onClick={() => setSort(sort === 'priority' ? 'priorityDesc' : 'priority')}>
                  優先順位<span aria-hidden="true">{sort === 'priority' ? '↑' : sort === 'priorityDesc' ? '↓' : '↕'}</span>
                </button>
              </th>
              <th className="status-column">ステータス</th><th className="source-column">検出元</th>
              <th className="activity-date">最終活動</th><th aria-label="詳細" />
            </tr></thead>
            <tbody>{visible.map(project => <tr key={project.id} onClick={() => void openProject(project.id)}>
              <td><div className="project-identity">
                <span className={'project-monogram tone-' + (project.name.codePointAt(0)! % 4)} aria-hidden="true">{initials(project.name)}</span>
                <div className="project-text">
                  <button className="project-name" type="button">{project.name}</button>
                  {candidateCount(project) > 0 && <button className="review-badge" type="button"
                    onClick={event => { event.stopPropagation(); void openProject(project.id, true); }}>
                    <Icon name="check" size={14} />完了候補 {candidateCount(project)}件
                  </button>}
                  {project.path && <div className="project-path" title={project.path}>{project.path}</div>}
                  {!project.path && project.purpose && <div className="project-path">{project.purpose}</div>}
                  <TaskSummary tasks={project.remainingTasks} />
                </div>
              </div></td>
              <td className="priority-column">{project.priority === null
                ? <span className="priority-unset">未設定</span>
                : <span className="project-priority">{project.priority}</span>}</td>
              <td className="project-status">{statusLabel(project.status)}</td>
              <td><div className="row-sources">{project.sources.length ? project.sources.map(source =>
                <SourceBadge source={source} key={source} />) : <span className="source-badge manual">—</span>}</div></td>
              <td className="activity-date">{project.lastActivity ? date.format(project.lastActivity) : '—'}</td>
              <td className="table-arrow"><Icon name="right" size={16} /></td>
            </tr>)}</tbody>
          </table> : <div className="empty">
            <div className="empty-icon"><Icon name={query ? 'search' : 'folder'} size={24} /></div>
            <h3>{loading || (scanning && !data.projects.length) ? 'プロジェクトを読み込み中'
              : query || filter !== 'all' || statusFilter.length > 0 ? (taskView ? '一致するタスクがありません' : '一致するプロジェクトがありません')
              : taskView ? '残タスクはありません' : 'プロジェクトがまだありません'}</h3>
            {!taskView && !loading && !scanning && !query && filter === 'all' && !statusFilter.length &&
              <button className="button secondary" onClick={() => setModal({ kind: 'new' })}><Icon name="plus" size={16} />新規追加</button>}
          </div>}
          <div className="registry-footer">
            <span><Icon name="clock" size={14} />最終スキャン {data.lastScan ? dateTime.format(data.lastScan) : '—'}</span>
            {data.scanRoot && <span className="footer-scope" title={data.scanRoot}>検出範囲　{data.scanRoot}</span>}
            <span className="footer-count">{resultCount} 件を表示</span>
          </div>
        </section>

        {data.exportFailed && <div className="notice error" role="alert">
          エージェント連携用の JSON を更新できませんでした。「JSON 書き出し」で再試行できます。
        </div>}
        {notice && <div className={'notice ' + (notice.error ? 'error' : '')} role={notice.error ? 'alert' : 'status'}>
          {!notice.error && <Icon name="check" size={17} />}{notice.text}
          <button className="icon-button" aria-label="通知を閉じる" onClick={() => setNotice(null)}><Icon name="close" size={16} /></button>
        </div>}
      </div>
    </main>

    {(modal?.kind === 'new' || modal?.kind === 'edit') &&
      <ProjectEditor project={modal.kind === 'edit' ? modal.project : undefined} commands={data.setupCommands} close={close}
        review={modal.kind === 'edit' && modal.review}
        onReviewed={project => {
          setModal({ kind: 'edit', project });
          setData(previous => ({ ...previous, projects: previous.projects.map(p => p.id === project.id ? project : p) }));
          void refresh().catch(showError);
        }} onSaved={async keepOpen => {
        if (modal.kind === 'new') { setFilter('all'); setStatusFilter([]); setQuery(''); }
        if (!keepOpen) close();
        try {
          await refresh();
          if (!keepOpen) setNotice({ text: 'プロジェクトを保存しました。' });
        } catch (error) { showError(error); }
      }} onDeleted={async id => {
        close();
        setData(previous => ({ ...previous, projects: previous.projects.filter(p => p.id !== id) }));
        setNotice({ text: '台帳から削除しました。元のフォルダーはそのままです。' });
        await refresh().catch(showError);
      }} />}
    {modal?.kind === 'commands' && <SetupCommandEditor commands={data.setupCommands} close={close} onSaved={async () => {
      await refresh();
      close();
      setNotice({ text: '連動コマンドの設定を保存しました。' });
    }} />}
    {modal?.kind === 'settings' && <ScopeEditor root={data.scanRoot} days={data.lookbackDays} close={close}
      onSaved={async () => { close(); await scan(); }} />}
    {modal?.kind === 'export' && <Modal title="JSON を書き出しました" close={close}>
      <div className="modal-body">
        <label className="field">保存先<input readOnly value={modal.path} onFocus={event => event.currentTarget.select()} /></label>
      </div>
      <div className="modal-actions">
        <button className="button secondary" onClick={close}>閉じる</button>
        <button className="button primary" onClick={() => {
          void navigator.clipboard.writeText(modal.path).then(() => setCopied(true)).catch(showError);
        }}>{copied ? 'コピーしました' : 'パスをコピー'}</button>
      </div>
    </Modal>}
  </div>;
}

const statusChoices: { value: StatusKey; label: string }[] = [{ value: 'unset', label: '未設定' }, ...projectStatuses];

function StatusPicker({ value, onChange }: { value: StatusFilter; onChange: (next: StatusFilter) => void }) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const pointer = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpen(false);
    };
    document.addEventListener('pointerdown', pointer);
    document.addEventListener('keydown', key);
    return () => {
      document.removeEventListener('pointerdown', pointer);
      document.removeEventListener('keydown', key);
    };
  }, [open]);

  function toggle(status: StatusKey) {
    const next = value.includes(status) ? value.filter(item => item !== status) : [...value, status];
    // 全部選んだ状態は「全ステータス」と同じなので空に戻す。
    onChange(next.length === statusChoices.length ? [] : statusChoices.map(item => item.value).filter(item => next.includes(item)));
  }

  const summary = !value.length ? '全ステータス'
    : value.length <= 2 ? value.map(status => statusChoices.find(item => item.value === status)!.label).join('・')
    : value.length + ' 件のステータス';

  return <div className="status-picker" ref={root}>
    <button type="button" className={'sort-box status-trigger ' + (value.length ? 'active' : '')} aria-haspopup="true" aria-expanded={open}
      aria-label={'ステータスで絞り込む: ' + summary} onClick={() => setOpen(!open)}>
      <span>{summary}</span><Icon name="down" size={14} />
    </button>
    {open && <div className="status-menu" role="group" aria-label="表示するステータス">
      <label className="status-option">
        <input type="checkbox" checked={!value.length} onChange={() => onChange([])} />全ステータス
      </label>
      <hr />
      {statusChoices.map(item => <label className="status-option" key={item.value}>
        <input type="checkbox" checked={value.includes(item.value)} onChange={() => toggle(item.value)} />{item.label}
      </label>)}
    </div>}
  </div>;
}
