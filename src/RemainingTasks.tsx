import { useEffect, useRef, useState } from 'react';
import { Icon } from './Icon';
import type { RemainingTask } from './types';

const importanceLabels = { high: '高', medium: '中', low: '低' };

function rowAt(x: number, y: number) {
  const row = document.elementFromPoint(x, y)?.closest<HTMLElement>('.task-row');
  return row ? Number(row.dataset.index) : null;
}

export function TaskSummary({ tasks }: { tasks: RemainingTask[] }) {
  const first = tasks[0];
  if (!first) return null;
  const rank = first.priority !== null ? `優先順位 ${first.priority}` : '';
  const level = first.importance ? `重要度 ${importanceLabels[first.importance]}` : '';
  const summary = [`残り${tasks.length}件`, rank, level, first.title].filter(Boolean).join(' · ');
  return <div className="task-summary" title={summary}>{summary}</div>;
}

export function TaskEditor({ tasks, busy, onChange }: {
  tasks: RemainingTask[]; busy: boolean; onChange: (tasks: RemainingTask[]) => void;
}) {
  const editor = useRef<HTMLFieldSetElement>(null);
  const pointer = useRef({ x: 0, y: 0, startY: 0 });
  const [dragging, setDragging] = useState<number | null>(null);
  const [target, setTarget] = useState<number | null>(null);
  const canMove = !busy && tasks.length > 1 && tasks.length <= 65535;

  // 長い一覧では、ダイアログの上下端にドラッグすると表示範囲を移動する。
  useEffect(() => {
    if (dragging === null || !editor.current) return;
    const dialog = editor.current.closest('dialog');
    const rows = editor.current.querySelectorAll('.task-row');
    if (!dialog || !rows.length) return;
    let frame: number;
    const track = () => {
      const { x, y, startY } = pointer.current;
      const rect = dialog.getBoundingClientRect();
      if (Math.abs(y - startY) >= 4 && x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom) {
        if (y < rect.top + 36 && rows[0].getBoundingClientRect().top < y - 8) dialog.scrollTop -= 8;
        if (y > rect.bottom - 36 && rows[rows.length - 1].getBoundingClientRect().bottom > y + 8) dialog.scrollTop += 8;
      }
      setTarget(rowAt(x, y));
      frame = requestAnimationFrame(track);
    };
    frame = requestAnimationFrame(track);
    return () => cancelAnimationFrame(frame);
  }, [dragging]);

  function move(from: number, to: number | null) {
    if (!canMove || to === null || from === to || to < 0 || to >= tasks.length) return;
    const next = [...tasks];
    const [moved] = next.splice(from, 1);
    next.splice(to, 0, moved);
    // 保存時の同順位・重要度による並べ替えでも、指定した順を維持する。
    onChange(next.map((task, index) => ({ ...task, priority: index + 1 })));
    editor.current?.querySelectorAll<HTMLButtonElement>('.task-grip')[to]?.focus();
  }

  function endDrag() {
    setDragging(null);
    setTarget(null);
  }

  function update(index: number, change: Partial<RemainingTask>) {
    onChange(tasks.map((task, i) => i === index ? { ...task, ...change } : task));
  }

  return <fieldset ref={editor} className="task-editor full-field" disabled={busy}>
    <legend>残タスク</legend>
    {tasks.length > 0 && <p className="field-hint">
      {canMove && <>左のつまみをドラッグすると、全タスクの優先順位を上から1、2、3…と振り直します。<br /></>}
      優先順位は1が最優先です。保存すると順位順に並び、同順位では重要度の高い順になります。
    </p>}
    {tasks.map((task, index) => <div className="task-row" key={index} data-index={index}
      data-dragging={dragging === index || undefined}
      data-drop={target === index && dragging !== null && dragging !== index ? (index < dragging ? 'before' : 'after') : undefined}>
      <button type="button" className="icon-button task-grip" disabled={!canMove}
        title="ドラッグまたは上下キーで並べ替え" aria-label={`残タスク${index + 1}を並べ替え`}
        onPointerDown={event => {
          if (!canMove || !event.isPrimary || event.button !== 0) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          pointer.current = { x: event.clientX, y: event.clientY, startY: event.clientY };
          setDragging(index);
        }}
        onPointerMove={event => {
          if (event.currentTarget.hasPointerCapture(event.pointerId)) {
            pointer.current.x = event.clientX;
            pointer.current.y = event.clientY;
          }
        }}
        onPointerUp={event => {
          if (dragging !== index || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
          endDrag();
          move(index, rowAt(event.clientX, event.clientY));
        }}
        onLostPointerCapture={endDrag}
        onKeyDown={event => {
          if (event.key === 'Escape' && dragging !== null) {
            event.preventDefault();
            endDrag();
          } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
            event.preventDefault();
            if (dragging === null) move(index, index + (event.key === 'ArrowUp' ? -1 : 1));
          }
        }}>
        <Icon name="grip" />
      </button>
      <label className="field">内容
        <input required pattern=".*\S.*" title="残タスクの内容を入力してください" placeholder="例　レビューを依頼する"
          value={task.title} onChange={event => update(index, { title: event.target.value })} />
      </label>
      <label className="field">重要度
        <select value={task.importance ?? ''} onChange={event =>
          update(index, { importance: (event.target.value || null) as RemainingTask['importance'] })}>
          <option value="">未設定</option>
          {Object.entries(importanceLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
      </label>
      <label className="field">優先順位
        <input type="number" min={1} max={65535} step={1} placeholder="未設定" value={task.priority ?? ''}
          onChange={event => update(index, { priority: event.target.value === '' ? null : event.target.valueAsNumber })} />
      </label>
      <button type="button" className="icon-button" title="削除" aria-label={`残タスク${index + 1}を削除`}
        onClick={() => onChange(tasks.filter((_, i) => i !== index))}><Icon name="close" size={16} /></button>
    </div>)}
    <button type="button" className="button secondary" onClick={() =>
      onChange([...tasks, { title: '', importance: null, priority: null }])}>
      <Icon name="plus" size={15} />タスクを追加
    </button>
  </fieldset>;
}
