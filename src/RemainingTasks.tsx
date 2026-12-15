import { Icon } from './Icon';
import type { RemainingTask } from './types';

const importanceLabels = { high: '高', medium: '中', low: '低' };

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
  function update(index: number, change: Partial<RemainingTask>) {
    onChange(tasks.map((task, i) => i === index ? { ...task, ...change } : task));
  }

  return <fieldset className="task-editor full-field" disabled={busy}>
    <legend>残タスク</legend>
    {tasks.length > 0 && <p className="field-hint">優先順位は1が最優先です。保存すると順位順に並び、同順位では重要度の高い順になります。</p>}
    {tasks.map((task, index) => <div className="task-row" key={index}>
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
