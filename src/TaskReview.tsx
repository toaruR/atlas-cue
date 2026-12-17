import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { Icon } from './Icon';
import type { Evidence, Project } from './types';

export function editableTasks(project: Project) {
  return project.remainingTasks.map((task, i) => ({ ...task, taskId: project.taskReview.active[i].id }));
}

export function candidateCount(project: Project) {
  return project.taskReview.active.filter(item => item.candidate).length;
}

const date = new Intl.DateTimeFormat('ja-JP', { dateStyle: 'medium', timeStyle: 'short' });
const importance = { high: '高', medium: '中', low: '低' };

function Proof({ evidence }: { evidence: Evidence }) {
  const [failed, setFailed] = useState('');
  return <>
    <p className="proof-note">{evidence.note}</p>
    {evidence.links.map((link, i) => <button key={i} type="button" className="proof-link"
      title={link} onClick={() => void invoke('open_evidence_link', { link }).catch(() => setFailed(link))}>
      {link} ↗
    </button>)}
    {failed && <label className="field">開けなかったリンクをコピー
      <input readOnly value={failed} onFocus={e => e.currentTarget.select()} />
    </label>}
  </>;
}

type Action = 'approve' | 'reject' | 'reopen' | 'undo' | 'propose';

export function TaskReviewPanel({ project, jump, busy, dirty, setBusy, onChange }: {
  project: Project; jump?: boolean; busy: boolean; dirty: boolean;
  setBusy: (busy: boolean) => void; onChange: (project: Project) => void;
}) {
  const { active, history } = project.taskReview;
  const candidates = active.flatMap((item, index) => item.candidate ? [{ ...item, index, evidence: item.candidate }] : []);
  const [selected, setSelected] = useState<string[]>([]);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [undo, setUndo] = useState<string[]>([]);
  const [manual, setManual] = useState('');
  const [note, setNote] = useState('');
  const [links, setLinks] = useState('');
  const panel = useRef<HTMLElement>(null);
  const manualDetails = useRef<HTMLDetailsElement>(null);
  const disabled = busy || dirty;

  useEffect(() => {
    if (!jump) return;
    const frame = requestAnimationFrame(() => {
      panel.current?.focus({ preventScroll: true });
      panel.current?.scrollIntoView({ block: 'start' });
    });
    return () => cancelAnimationFrame(frame);
  }, [jump]);

  async function act(action: Action, taskIds: string[]) {
    if (disabled || !taskIds.length) return;
    setBusy(true);
    setError('');
    const args = { id: project.id, expectedUpdatedAt: project.updatedAt };
    try {
      const updated = action === 'propose'
        ? await invoke<Project>('propose_completion', { ...args, taskId: taskIds[0],
          evidence: { note, links: links.split('\n').map(link => link.trim()).filter(Boolean) } })
        : await invoke<Project>('review_completion', { ...args, action, taskIds });
      onChange(updated);
      setSelected([]);
      setUndo(action === 'approve' ? taskIds : []);
      setMessage({
        approve: `${taskIds.length}件を完了しました。`, reject: '差し戻しました。残タスクに残ります。',
        undo: '完了を取り消しました。', reopen: '残タスクの末尾に戻しました。', propose: '完了候補に追加しました。',
      }[action]);
      if (action === 'propose') {
        setManual(''); setNote(''); setLinks('');
        if (manualDetails.current) manualDetails.current.open = false;
      }
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
      requestAnimationFrame(() => panel.current?.scrollIntoView({ block: 'start' }));
    }
  }

  if (!active.length && !history.length) return null;
  return <section className="task-review full-field" ref={panel} tabIndex={-1} aria-label="タスクの完了確認">
    {message && <div className="review-result" role="status">{message}
      {undo.length > 0 && <button type="button" disabled={disabled} onClick={() => void act('undo', undo)}>元に戻す</button>}
    </div>}
    {error && <div className="form-error" role="alert">{error}</div>}
    {dirty && <p className="field-hint">完了操作の前に、残タスクやフォルダーの変更を保存してください。</p>}
    {candidates.length > 0 && <div className="review-list">
      <div className="review-heading">
        <strong>完了候補 {candidates.length}件</strong>
        {candidates.length > 1 && <button type="button" className="button primary" disabled={disabled || !selected.length}
          onClick={() => void act('approve', selected)}>選択した{selected.length}件を完了</button>}
      </div>
      <p className="field-hint">根拠を確認して完了にすると、すぐに履歴に移ります。</p>
      {candidates.map(item => {
        const index = item.index;
        const task = project.remainingTasks[index];
        return <article key={item.id} className="review-card">
          <label className="review-title">
            {candidates.length > 1 && <input type="checkbox" disabled={disabled} checked={selected.includes(item.id)}
              onChange={e => setSelected(e.target.checked ? [...selected, item.id] : selected.filter(id => id !== item.id))} />}
            {item.title}
          </label>
          <small>残タスク {index + 1} · 優先順位 {task.priority ?? '未設定'} · 重要度 {task.importance ? importance[task.importance] : '未設定'}</small>
          <Proof evidence={item.evidence} />
          <div className="review-actions">
            <button type="button" className="button secondary" disabled={disabled} onClick={() => void act('reject', [item.id])}>差し戻す</button>
            <button type="button" className="button primary" disabled={disabled} onClick={() => void act('approve', [item.id])}>
              <Icon name="check" size={15} />完了にする
            </button>
          </div>
        </article>;
      })}
    </div>}
    {history.length > 0 && <details className="review-history">
      <summary>完了履歴（{history.length}件）</summary>
      {[...history].reverse().map(entry => <article key={entry.taskId + entry.revision} className="review-card">
        <strong>{entry.task.title}</strong>
        <small>{date.format(new Date(entry.completedAt))} 完了 · {entry.confirmedBy} · 元の順位 {entry.task.priority ?? '未設定'}</small>
        <Proof evidence={entry.evidence} />
        {entry.reopenedAt ? <small>{date.format(new Date(entry.reopenedAt))} 再開済み</small> :
          <button className="button secondary" type="button" disabled={disabled}
            onClick={() => void act('reopen', [entry.taskId])}>再開する</button>}
      </article>)}
    </details>}
    {active.length > candidates.length && <details className="review-manual" ref={manualDetails}>
      <summary>自分で完了候補を追加</summary>
      <label className="field">残タスク
        <select disabled={disabled} value={manual} onChange={event => setManual(event.target.value)}>
          <option value="">タスクを選択</option>
          {active.map((item, i) => !item.candidate && <option key={item.id} value={item.id}>{i + 1}. {item.title}</option>)}
        </select>
      </label>
      <label className="field">確認根拠（必須）
        <textarea disabled={disabled} value={note} onChange={event => setNote(event.target.value)} maxLength={1200}
          placeholder="確認した環境、結果、未確認の範囲" />
      </label>
      <label className="field">リンク（任意・1行に1件）
        <textarea disabled={disabled} value={links} onChange={event => setLinks(event.target.value)} placeholder="https://… または codex://threads/…" />
      </label>
      <button type="button" className="button secondary" disabled={disabled || !manual || !note.trim()}
        onClick={() => void act('propose', [manual])}>候補に追加</button>
    </details>}
  </section>;
}
