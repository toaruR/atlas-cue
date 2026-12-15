export type Source = 'codex' | 'claude' | 'agy' | 'cursor';
export type ProjectStatus = 'not_started' | 'in_progress' | 'waiting' | 'on_hold' | 'completed';

export type RemainingTask = {
  title: string;
  importance: 'high' | 'medium' | 'low' | null;
  priority: number | null;
};

export type ProjectDraft = {
  name: string;
  path: string;
  status: ProjectStatus | null;
  priority: number | null;
  purpose: string;
  goal: string;
  progress: string;
  nextStep: string;
  remainingTasks: RemainingTask[];
  links: string;
};

export type Project = ProjectDraft & {
  id: string;
  sources: Source[];
  updatedAt: number;
  lastActivity: number | null;
  contextSources?: Partial<Record<'purpose' | 'goal' | 'progress' | 'nextStep', {
    sources: string[];
    inferredAt: number;
  }>>;
};

export type SetupCommand = {
  id: string;
  label: string;
  program: string;
  workingDirectory: string;
  args: string[];
};

export type SetupSelection = { initializeGit: boolean; commandIds: string[] };

export type SetupStep = {
  commandId: string | null;
  label: string;
  status: 'succeeded' | 'already_present' | 'failed' | 'pending';
  detail: string | null;
};

export type Creation = { projectId: string; steps: SetupStep[] };

export type Dashboard = {
  projects: Project[];
  setupCommands: SetupCommand[];
  scanRoot: string | null;
  lastScan: number | null;
  lookbackDays: number;
  exportFailed: boolean;
};

export type ScanReport = {
  added: number;
  detected: number;
  unavailableSources: number;
};

export const emptyDraft: ProjectDraft = {
  name: '', path: '', status: null, priority: null, purpose: '', goal: '', progress: '', nextStep: '', remainingTasks: [], links: '',
};
