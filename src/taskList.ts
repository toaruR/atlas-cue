import type { Project } from './types';

export function rankedTasks(projects: readonly Project[]) {
  const rows = projects.flatMap(project => project.remainingTasks.map((task, index) => ({
    project,
    task,
    review: project.taskReview.active[index],
    score: project.priority == null || task.priority == null ? null : project.priority * task.priority,
  })));
  // Stable sort keeps dashboard and saved task order for ties, including unset scores.
  return rows.sort((a, b) => {
    if (a.score === b.score) return 0;
    if (a.score === null) return 1;
    if (b.score === null) return -1;
    return a.score - b.score;
  });
}
