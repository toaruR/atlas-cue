import assert from 'node:assert/strict';
import test from 'node:test';
import { rankedTasks } from '../src/taskList.ts';

function project(id, priority, ranks) {
  const remainingTasks = ranks.map((rank, i) => ({ title: id + i, priority: rank, importance: null }));
  const active = remainingTasks.map(({ title }, i) => ({ id: id + i, title, candidate: null }));
  return { id, priority, remainingTasks, taskReview: { active, history: [] } };
}

test('ranks by product without changing saved priorities or order', () => {
  const projects = [project('A', 3, [2, 4]), project('B', 1, [3, 11]), project('C', 65535, [65535])];
  const before = structuredClone(projects);
  assert.deepEqual(rankedTasks(projects).map(row => [row.task.title, row.score]), [
    ['B0', 3], ['A0', 6], ['B1', 11], ['A1', 12], ['C0', 4294836225],
  ]);
  assert.deepEqual(projects, before);
});

test('keeps dashboard order and task order for ties and missing priorities', () => {
  const projects = [project('Z', 2, [3, 3, null]), project('B', null, [1, null]), project('A', 3, [2, null])];
  assert.deepEqual(rankedTasks(projects).map(row => [row.task.title, row.score]), [
    ['Z0', 6], ['Z1', 6], ['A0', 6], ['Z2', null], ['B0', null], ['B1', null], ['A1', null],
  ]);
});

test('preserves pending review identity for duplicate titles and excludes approved history', () => {
  const p = project('A', 2, [1, 2]);
  p.remainingTasks[1].title = p.taskReview.active[1].title = 'A0';
  p.taskReview.active[1].candidate = { note: 'tested', links: [] };
  p.taskReview.history.push({ taskId: 'done', task: { title: 'approved', priority: 1 } });
  assert.deepEqual(rankedTasks([p]).map(({ task, review }) => [task.title, review.id, !!review.candidate]), [
    ['A0', 'A0', false], ['A0', 'A1', true],
  ]);
  p.remainingTasks = [];
  assert.deepEqual(rankedTasks([p]), []);
});
