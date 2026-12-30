// Saved agents in the UI (#141, R23): pure helpers, tested in agents.test.ts.
import type { AgentDef, AgentView, AssignmentRow, FlowStageView, Job, JobAgent, Tier } from './types';
import type { PermissionMode } from './modes';

/** The New job form's fields an agent can fill (the names of its state). */
export interface JobForm {
  runtime: string;
  model: string;
  autonomy: string;
  mode: PermissionMode | '';
}

export const FORM_DEFAULTS: JobForm = { runtime: '', model: '', autonomy: '', mode: '' };

export type FormField = keyof JobForm;

/** Picking an agent fills the fields it sets and marks them "from agent"; the
 *  fields a previous agent filled go back to their defaults first. A field
 *  the user then edits loses its mark (`unmark`). `form` is not changed. */
export function fillFromAgent(
  agent: AgentDef | undefined,
  form: JobForm,
  previous: readonly FormField[] = [],
): { form: JobForm; marks: FormField[] } {
  const out: JobForm = { ...form };
  for (const k of previous) (out as Record<FormField, string>)[k] = FORM_DEFAULTS[k];
  const marks: FormField[] = [];
  if (!agent) return { form: out, marks };
  const set = <K extends FormField>(k: K, v: JobForm[K] | undefined) => {
    if (v === undefined || v === '') return;
    out[k] = v;
    marks.push(k);
  };
  set('runtime', agent.runtime);
  set('model', agent.models?.[agent.runtime]);
  set('autonomy', agent.autonomy);
  set('mode', agent.permissionMode);
  return { form: out, marks };
}

export const unmark = (marks: readonly FormField[], field: FormField): FormField[] => marks.filter((m) => m !== field);

/** The agent sets nothing the New job form also has: the job's own values
 *  (else the profile's and Settings') apply, as with no agent (R-041a). */
export const setsNothing = (a: AgentDef): boolean =>
  !a.runtime && !a.autonomy && !a.permissionMode && !a.provider && Object.keys(a.models ?? {}).length === 0;

/** Pickers offer an agent unless it is archived or cannot start jobs now (R15, R18). */
export const pickable = (a: AgentView): boolean => a.status !== 'archived' && !a.broken;

/** The profile fields `profileMarks` reads (`POST /repos/resolve` → `profile`). */
export interface ProfileLimits {
  name: string;
  autonomy?: string;
  permissionMode?: string;
  sensitivePaths?: string[];
  maxDiffLines?: number;
  jobTokenBudget?: number;
}

export type MarkKind = 'caps' | 'adds' | 'tightens';
export interface ProfileMark { kind: MarkKind; profile: string; text: string; lowered: boolean }

const AUTONOMY_RANK = ['ask', 'important', 'never'];
const MODE_RANK = ['ask', 'edits', 'auto', 'all'];
const rank = (order: string[], v: string | undefined) => (v === undefined ? -1 : order.indexOf(v));

/** The agent's fields a matching profile overrides or tightens (R13, R23):
 *  autonomy and tool permissions are "at most" values (`lowered` when the
 *  agent's is looser), sensitive paths are added to, and the smaller diff
 *  limit and token budget win. Only fields the profile sets are returned. */
export function profileMarks(a: Pick<AgentDef, 'autonomy' | 'permissionMode' | 'sensitivePaths' | 'maxDiffLines' | 'jobTokenBudget'>, p: ProfileLimits | null | undefined): Partial<Record<'autonomy' | 'permissionMode' | 'sensitivePaths' | 'maxDiffLines' | 'jobTokenBudget', ProfileMark>> {
  const out: ReturnType<typeof profileMarks> = {};
  if (!p) return out;
  if (p.autonomy) {
    const lowered = rank(AUTONOMY_RANK, a.autonomy) > rank(AUTONOMY_RANK, p.autonomy);
    out.autonomy = { kind: 'caps', profile: p.name, lowered, text: `at most ${p.autonomy}${lowered ? `, so ${a.autonomy} becomes ${p.autonomy}` : ''}` };
  }
  if (p.permissionMode) {
    const lowered = rank(MODE_RANK, a.permissionMode) > rank(MODE_RANK, p.permissionMode);
    out.permissionMode = { kind: 'caps', profile: p.name, lowered, text: `at most ${p.permissionMode}${lowered ? `, so ${a.permissionMode} becomes ${p.permissionMode}` : ''}` };
  }
  if (p.sensitivePaths?.length) {
    out.sensitivePaths = { kind: 'adds', profile: p.name, lowered: false, text: `added to the profile's ${p.sensitivePaths.length} path${p.sensitivePaths.length === 1 ? '' : 's'}` };
  }
  if (p.maxDiffLines) {
    const lowered = a.maxDiffLines !== undefined && a.maxDiffLines > p.maxDiffLines;
    out.maxDiffLines = { kind: 'tightens', profile: p.name, lowered, text: `the smaller of this and ${p.maxDiffLines}` };
  }
  if (p.jobTokenBudget) {
    const lowered = !!a.jobTokenBudget && a.jobTokenBudget > p.jobTokenBudget;
    out.jobTokenBudget = { kind: 'tightens', profile: p.name, lowered, text: `the smaller of this and ${p.jobTokenBudget}` };
  }
  return out;
}

export interface FieldDiff { field: string; label: string; from: string; to: string }

const FIELDS: [keyof AgentDef, string][] = [
  ['description', 'Description'],
  ['runtime', 'Runtime'],
  ['provider', 'Model provider'],
  ['tier', 'Model tier'],
  ['models', 'Models'],
  ['fallbackRuntime', 'Fallback runtime'],
  ['autonomy', 'Autonomy'],
  ['permissionMode', 'Tool permissions'],
  ['instructions', 'Instructions'],
  ['jobTokenBudget', 'Token budget per job'],
  ['sensitivePaths', 'Sensitive paths'],
  ['maxDiffLines', 'Max diff lines'],
  ['skills', 'Skills'],
  ['maxLiveJobs', 'Live jobs at once'],
];

/** One value as a line of text; empty when the field is not set. */
export function show(field: keyof AgentDef, v: unknown): string {
  if (v === undefined || v === null || v === '') return '';
  if (field === 'models') return Object.entries(v as Record<string, string>).map(([k, m]) => `${k}: ${m}`).join(', ');
  if (Array.isArray(v)) return v.join(', ');
  return String(v);
}

/** What changed between two versions of an agent, field by field (R11, R23).
 *  `from` and `to` are empty text for a field that is not set. */
export function versionDiff(from: AgentDef, to: AgentDef): FieldDiff[] {
  const out: FieldDiff[] = [];
  for (const [field, label] of FIELDS) {
    const a = show(field, from[field]);
    const b = show(field, to[field]);
    if (a !== b) out.push({ field, label, from: a, to: b });
  }
  return out;
}

/** The saved agent a job's session runs with now (D26), if any. */
export const jobAgent = (job: Pick<Job, 'agents' | 'currentAgent'>): JobAgent | undefined =>
  job.currentAgent ? job.agents?.[job.currentAgent] : undefined;

/** The job has agents at all (started from, or attached to, a saved agent). */
export const hasAgents = (job: Pick<Job, 'agents'>): boolean => Object.keys(job.agents ?? {}).length > 0;

/** The job started with, or was attached to, agent `id`. */
export const usesAgent = (job: Pick<Job, 'agents'>, id: string): boolean => !!job.agents?.[id];

/** The short name of an agent in running and past work: the name without its
 *  `<source>-` prefix. Mirrors `agent_def::label` in Rust. */
export const agentLabel = (name: string, source?: string | null): string => {
  const rest = source && name.startsWith(`${source}-`) ? name.slice(source.length + 1) : '';
  return rest || name;
};

export const NO_AGENT_LANE = 'No agent';

/** The group of a job when jobs are grouped by agent (Herd `?group=agent`,
 *  Board `?lanes=agent-def`): the snapshot's name, else `No agent`. */
export function agentLane(job: Pick<Job, 'agents' | 'currentAgent'>): string {
  const a = jobAgent(job);
  return a ? agentLabel(a.name, a.source) : NO_AGENT_LANE;
}

/** Lane names in name order, `No agent` last. */
export function agentLaneOrder(names: string[]): string[] {
  const rank = (n: string) => (n === NO_AGENT_LANE ? 1 : 0);
  return [...new Set(names)].sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
}

/** A queued job waits for its agent's `maxLiveJobs`, not for a free slot (R16):
 *  its agent has as many live jobs as it may. Nothing is stored. */
export function waitsForAgent(job: Pick<Job, 'status' | 'agents' | 'currentAgent'>, agents: readonly Pick<AgentView, 'id' | 'liveJobs' | 'maxLiveJobs'>[]): boolean {
  const cur = jobAgent(job);
  if (job.status !== 'queued' || !cur) return false;
  const a = agents.find((x) => x.id === cur.id);
  return !!a && a.liveJobs >= a.maxLiveJobs;
}

/** The saved agent a job started from, when it still exists. */
export const agentOf = (job: Pick<Job, 'agents' | 'currentAgent'>, agents: readonly AgentView[] | undefined): AgentView | undefined => {
  const cur = jobAgent(job);
  return cur ? agents?.find((a) => a.id === cur.id) : undefined;
};

/** The agent has a newer version than the job started with (R23). */
export const changedSince = (job: Pick<Job, 'agents' | 'currentAgent'>, agent: Pick<AgentView, 'version'> | undefined): boolean => {
  const cur = jobAgent(job);
  return !!cur && !!agent && agent.version > cur.version;
};

export const STATUS_LABEL: Record<AgentView['status'], string> = {
  archived: 'archived',
  'needs-you': 'needs you',
  working: 'working',
  idle: 'idle',
};

/** The edit form's text boxes → the body of `PUT /agents/{id}`; empty text
 *  clears a field (like the CLI). `base` is what the form started from. */
export interface AgentForm {
  name: string;
  description: string;
  runtime: string;
  provider: string;
  tier: Tier;
  model: string;
  fallbackRuntime: string;
  autonomy: string;
  permissionMode: string;
  instructions: string;
  jobTokenBudget: string;
  sensitivePaths: string;
  mcpTools: string;
  maxDiffLines: string;
  maxLiveJobs: string;
}

export function toForm(a?: AgentDef, defaultRuntime = ''): AgentForm {
  return {
    name: a?.name ?? '',
    description: a?.description ?? '',
    runtime: a?.runtime ?? '',
    provider: a?.provider ?? '',
    tier: a?.tier ?? 'medium',
    model: a?.models?.[a.runtime || defaultRuntime] ?? '',
    fallbackRuntime: a?.fallbackRuntime ?? '',
    autonomy: a?.autonomy ?? '',
    permissionMode: a?.permissionMode ?? '',
    instructions: a?.instructions ?? '',
    jobTokenBudget: a?.jobTokenBudget ? String(a.jobTokenBudget) : '',
    sensitivePaths: (a?.sensitivePaths ?? []).join('\n'),
    mcpTools: (a?.mcpTools ?? []).join('\n'),
    maxDiffLines: a?.maxDiffLines ? String(a.maxDiffLines) : '',
    maxLiveJobs: String(a?.maxLiveJobs ?? 1),
  };
}

/** One tool name per line, blanks dropped (the `mcpTools` boxes). */
export const toolLines = (s: string): string[] => s.split('\n').map((x) => x.trim()).filter(Boolean);

/** The request body for the form; `old` keeps the models of other runtimes,
 *  the skills and the other fields the form has no box for. The model of an
 *  agent on the default runtime (empty) is kept under `defaultRuntime`. */
export function fromForm(f: AgentForm, old?: AgentDef, defaultRuntime = ''): Record<string, unknown> {
  const text = (s: string) => (s.trim() === '' ? undefined : s.trim());
  const num = (s: string) => (s.trim() === '' ? undefined : Number(s));
  const models = { ...(old?.models ?? {}) };
  const runtime = f.runtime || defaultRuntime;
  if (f.model.trim() && runtime) models[runtime] = f.model.trim();
  else delete models[runtime];
  return {
    name: f.name.trim(),
    description: f.description.trim(),
    runtime: f.runtime,
    provider: text(f.provider),
    tier: f.tier,
    models,
    fallbackRuntime: text(f.fallbackRuntime),
    autonomy: text(f.autonomy),
    permissionMode: text(f.permissionMode),
    instructions: f.instructions.trim() === '' ? undefined : f.instructions,
    jobTokenBudget: num(f.jobTokenBudget),
    sensitivePaths: f.sensitivePaths.split('\n').map((s) => s.trim()).filter(Boolean),
    mcpTools: toolLines(f.mcpTools),
    maxDiffLines: num(f.maxDiffLines),
    skills: old?.skills ?? [],
    maxLiveJobs: Number(f.maxLiveJobs) || 1,
  };
}

/** A job's name-like slug: lowercase letters, digits and `-`, up to 41 characters (R10). */
export function slugify(s: string): string {
  return s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 41).replace(/-+$/, '');
}

/** The suggestion is on offer: the job has no agent, the daemon made one and it was not dismissed (R30, R32). */
export const suggestionOpen = (job: Pick<Job, 'agents' | 'suggestion'>): boolean =>
  !hasAgents(job) && !!job.suggestion && !job.suggestion.dismissed;

/** Mark done is for a job with no workflow, between turns (R30). */
export const canMarkDone = (job: Pick<Job, 'flow' | 'status'>): boolean =>
  (!job.flow || job.flow === 'none') && ['idle', 'waiting-input', 'paused', 'parked'].includes(job.status);

/** A job that shipped into a repository with no remote waits for the user: add
 *  one (and ship again) or finish locally (R9, R10). */
export const canShipWithoutOrigin = (job: Pick<Job, 'noOrigin' | 'gate' | 'status'>): boolean =>
  !!job.noOrigin && !job.gate && ['idle', 'paused'].includes(job.status);

/** The flows a job can be promoted to: a waiting quick job to plan or feature,
 *  a plan job to feature; none with a pull request, no remote or no worktree
 *  (R6, R7). Mirrors `Daemon::promote`. */
export function promoteTargets(job: Pick<Job, 'pack' | 'flow' | 'status' | 'prUrl' | 'noOrigin' | 'worktreeRemovedAt'>): ('plan' | 'feature')[] {
  if (job.pack !== 'xherd' || job.prUrl || job.noOrigin || job.worktreeRemovedAt != null
    || !['idle', 'waiting-input', 'paused', 'error'].includes(job.status)) return [];
  if (job.flow === 'quick') return ['plan', 'feature'];
  return job.flow === 'plan' ? ['feature'] : [];
}

/** Only a cancelled job is offered "Continue as new job": a done job's pull
 *  request was merged, so there is nothing to continue. (`Daemon::continue_job`
 *  still accepts a done job, for the CLI.) */
export const canContinue = (job: Pick<Job, 'status'>): boolean =>
  job.status === 'cancelled';

/** The "Save as agent" form, pre-filled from what the job ran with (R31): the
 *  effective settings, a name and description from the repository and the flow,
 *  and the job's own draft (name, description, instructions) over them. */
export function fillFromJob(job: Job): AgentForm {
  const flow = job.flow ?? 'none';
  const repoDir = (job.repo ?? '').split('/').filter(Boolean).pop() ?? '';
  const form = toForm();
  form.name = slugify(`${repoDir || 'agent'}-${flow}`);
  form.description = repoDir ? `${flow === 'none' ? 'Work' : `${flow} work`} on ${repoDir}` : '';
  form.runtime = job.runtime ?? 'claude-code';
  form.provider = job.provider ?? '';
  form.model = job.model ?? '';
  form.autonomy = job.autonomy && job.autonomy !== 'never' ? job.autonomy : '';
  form.permissionMode = job.permissionMode ?? '';
  const d = job.agentDraft;
  if (d) {
    if (slugify(d.name) === d.name && d.name) form.name = d.name;
    if (d.description) form.description = d.description;
    form.instructions = d.instructions;
  }
  return form;
}

/** What runs a stage of the job's workflow now: a name from the job's own
 *  snapshot, and whether its gate always waits for the user (D26, R42). */
export interface StageRun { stage: string; agent?: string; human: boolean; current: boolean }

/** The agent of each stage from the job's snapshot, in flow order. */
export function stageRuns(job: Pick<Job, 'agents' | 'stageAgents' | 'currentAgent' | 'stage'>, stages: readonly { id: string }[]): StageRun[] {
  return stages.map((s) => {
    const sa = job.stageAgents?.[s.id];
    const a = sa ? job.agents?.[sa.agent] : undefined;
    return { stage: s.id, agent: a ? agentLabel(a.name, a.source) : undefined, human: !!sa?.human, current: job.stage === s.id };
  });
}

/** What a stage resolves to in the New job form: the agent picked for this
 *  stage, else the stage's assignment, else the job's agent, else the stage
 *  before's (R37). `from` says which. */
export interface StagePick { stage: string; agent?: string; from: 'override' | 'assignment' | 'job' | 'previous' | 'none'; human: boolean; broken?: string }

export function resolveStages(
  stages: readonly FlowStageView[],
  jobAgent: string | undefined,
  overrides: Readonly<Record<string, string>>,
): StagePick[] {
  let prev: string | undefined;
  return stages.map((s) => {
    let agent: string | undefined;
    let from: StagePick['from'] = 'none';
    if (overrides[s.id]) { agent = overrides[s.id]; from = 'override'; }
    else if (s.assigned && s.agent) { agent = s.agent; from = 'assignment'; }
    else if (jobAgent) { agent = jobAgent; from = 'job'; }
    else if (prev) { agent = prev; from = 'previous'; }
    prev = agent;
    return { stage: s.id, agent, from, human: s.human, broken: from === 'assignment' ? s.broken : undefined };
  });
}

/** The `agents` body of a new job: only the stages the user changed from what
 *  they would resolve to anyway. */
export function stageOverrides(chosen: Readonly<Record<string, string>>): Record<string, string> {
  return Object.fromEntries(Object.entries(chosen).filter(([, v]) => v));
}

/** The editor rows → `PUT /flows/{pack}/{flow}/assignments`: stages with an agent. */
export function assignmentRows(edit: readonly { stage: string; agent: string; human: boolean }[], agents: readonly Pick<AgentView, 'id' | 'name'>[]): AssignmentRow[] {
  const out: AssignmentRow[] = [];
  for (const e of edit) {
    const a = agents.find((x) => x.name === e.agent);
    if (a) out.push({ stage: e.stage, agentId: a.id, human: e.human });
  }
  return out;
}

/** The agent name a Board card shows: the job's agent for that stage, else
 *  (a job with no workflow has no stages) its current agent. */
export function agentFor(job: Pick<Job, 'agents' | 'stageAgents' | 'currentAgent'>, stage?: string): string | undefined {
  const sa = stage ? job.stageAgents?.[stage] : undefined;
  const a = (sa ? job.agents?.[sa.agent] : undefined) ?? (stage ? undefined : jobAgent(job));
  return a ? agentLabel(a.name, a.source) : undefined;
}
