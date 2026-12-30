// Wire types: the daemon's JSON (camelCase fields, kebab-case enum values).

export type Status =
  | 'queued' | 'running' | 'waiting-input' | 'blocked' | 'idle' | 'parked'
  | 'paused' | 'watching' | 'done' | 'cancelled' | 'error';

export type Role =
  | 'explore' | 'spec' | 'design' | 'tasks' | 'implement' | 'review' | 'ship' | 'pr' | 'custom';

export interface HashedFile { path: string; sha256: string }

export interface Task {
  id: string;
  title: string;
  status: 'todo' | 'doing' | 'done' | 'blocked';
  depends: string[];
  files: string[];
  evidence?: string;
  verify?: string;
  blockedReason?: string;
  /** Where the task came from; absent = the approved task list. */
  source?: 'review' | 'pr';
}

/** A comment on the pull request (R-304); `body` is untrusted text. */
/** One check run of the pull request; `link` is host text (show only https). */
export interface PrCheck {
  name: string;
  bucket: 'pass' | 'fail' | 'pending' | 'skipping' | 'cancel' | string;
  workflow?: string;
  link?: string;
}

/** A failed check's log tail (`GET /jobs/{id}/checks/log`); `log` is host text,
 *  untrusted: show it as plain text only. `log: null` carries a `reason`. */
export interface CheckLog {
  name: string;
  log: string | null;
  truncated?: boolean;
  reason?: string;
}

export interface PrReviewer {
  name: string;
  state: 'pending' | 'approved' | 'changes-requested' | 'commented' | 'dismissed';
}

export interface PrComment {
  id: string;
  kind: string;
  author: string;
  body: string;
  url?: string;
  createdAt?: string;
  path?: string;
  line?: number;
  inReplyTo?: string;
}

export type Decision = 'fix' | 'reply' | 'skip';

/** What to do about a comment: the agent's proposal or the user's decision (R-306). */
export interface Verdict {
  id: string;
  decision: Decision;
  note?: string;
  reply?: string;
}

export type Severity = 'minor' | 'major' | 'blocker';

/** A finding of `review.md`; `resolved`: the tasks that fix it are done. */
export interface Finding {
  id: string;
  title: string;
  severity: Severity;
  location?: string;
  fixed?: string[];
  left?: string;
  resolved: boolean;
}

export interface Commit {
  id: string;
  subject: string;
  /** The full commit message (as proposed, or as the user edited it). */
  message?: string;
  files: string[];
  status: 'proposed' | 'approved' | 'done' | 'dropped';
  tasks: string[];
  sha?: string;
  needsHuman?: string;
  /** Whether the commit is on the local `origin/<branch>` ref; absent when
   *  there is no such ref or the commit is not done. */
  pushed?: boolean;
}

export type Gate =
  | { kind: 'docs'; stage: string; role: Role; files: HashedFile[]; next?: string; needsHuman?: string; questions?: string[]; asked?: string[] }
  | ({ kind: 'commit' } & Commit)
  | { kind: 'pr-triage'; count: number }
  | { kind: 'pr-replies'; count: number }
  | { kind: 'question'; text: string }
  | { kind: 'flow-pick'; pack: string; flow: string; reason: string };

/** An agent's ticket (#114): a key (`PAY-412`, `#12`), an issue URL, or both. */
export interface Ticket { key?: string; url?: string }

/** POST /tickets/resolve: the key a ticket text stands for and the tracker that reads it. */
export interface TicketFound { key: string | null; url: string | null; tracker: string | null; repo: string | null }

/** POST /tickets/preview: what a tracker says about a ticket before the job exists. `tracker: null` when none reads it. Title is untrusted text. */
export interface TicketPreview { tracker: string | null; title?: string | null; state?: string | null; url?: string | null }


/** What a job keeps of the saved agent it started from (R12). */
export interface StageAgent { agent: string; human: boolean }

export interface JobAgent {
  id: string;
  name: string;
  version: number;
  /** The flow plugin that provides the agent; its name carries a `<source>-` prefix. */
  source?: string;
  instructions?: string;
  sensitivePaths?: string[];
  maxDiffLines?: number;
  jobTokenBudget?: number;
  /** What the job runs this agent on; the agent's fallback when its runtime was off (R36, R40). */
  runtime?: string;
  fellBack?: boolean;
  autonomy?: string;
  permissionMode?: string;
  model?: string;
  /** The provider connection the job resolved (R6): its name only. */
  provider?: string;
  launch?: string[];
  /** What became of each skill the agent lists, set at creation (R26, R27). */
  skills?: SkillCopy[];
  /** The agent's memory when the job was created (R28). */
  memory?: string;
}

/** A skill copied into the job's worktree, or skipped with the reason. */
export interface SkillCopy { name: string; sha256: string; installed: boolean; skipped?: string }

/** A value a repo profile's ceiling lowered at creation or since (R12a). */
export interface Lowered { field: 'autonomy' | 'permissionMode' | string; from: string; to: string; profile: string }

/** How capable an agent's model should be; each runtime says which model that is. */
export type Tier = 'high' | 'medium' | 'low';

/** A saved agent (R10): a named, versioned setup that jobs start from. */
export interface AgentDef {
  id: string;
  name: string;
  description: string;
  version: number;
  /** The flow plugin that provides the agent; its name carries a `<source>-` prefix. */
  source?: string;
  /** Empty = the default runtime (the repo profile's, else Settings'). */
  runtime: string;
  tier: Tier;
  models?: Record<string, string>;
  /** Used once, at job creation, when `runtime` is switched off (R36). */
  fallbackRuntime?: string;
  /** A model provider connection by name (R5); absent = the profile's or default one, else the runtime's own login. */
  provider?: string;
  autonomy?: 'ask' | 'important' | 'never';
  permissionMode?: import('./modes').PermissionMode;
  instructions?: string;
  jobTokenBudget?: number;
  sensitivePaths?: string[];
  maxDiffLines?: number;
  skills?: string[];
  /** MCP tools the job's agent may call without asking, `mcp__server__tool` (issue #292). */
  mcpTools?: string[];
  maxLiveJobs: number;
  createdAt: number;
  updatedAt: number;
  archivedAt?: number;
}

export type AgentStatus = 'archived' | 'needs-you' | 'working' | 'idle';

/** `GET /agents` row: the settings plus what is derived from its jobs (R17, R19). */
export interface AgentView extends AgentDef {
  status: AgentStatus;
  /** Why jobs cannot start from it now (R15). */
  broken?: string;
  liveJobs: number;
  lastJob: string | null;
  tokensToday: number;
}

/** The job moved to its agent's fallback runtime at a usage limit (#280). */
export interface LimitMove { from: string; to: string; at: number }

/** The job is paused until a runtime's usage limit resets (#280); `resetFromBanner` false = the configured wait. */
export interface LimitWait { runtime: string; retryAt: number; resetFromBanner?: boolean }

/** A choice list the agent wrote as text, and the question it asks (R-518). */
export interface TextQuestion { question: string; options: { marker: string; text: string }[] }

/** Copy and setup of the repo profile, run before the agent starts (#340). */
export interface Setup {
  state: 'pending' | 'running' | 'failed' | 'done';
  /** `copy` or the command of the step running or failed. */
  step?: string;
  index: number;
  total: number;
  /** Of the failed step only. */
  output?: string;
  warnings?: string[];
}

export interface Job {
  id: string;
  setup?: Setup;
  /** The profile's teardown commands before the worktree is removed (#362). */
  teardown?: Setup;
  limitMove?: LimitMove;
  limitWait?: LimitWait;
  /** Lowercase slug: what the UI shows, the tmux session and worktree folder. */
  name: string;
  ticket?: Ticket;
  /** `<KEY>-<name>` with a ticket key, else the name. */
  branch: string;
  status: Status;
  /** Background tasks the agent's last stop left running; absent when none. */
  backgroundTasks?: number;
  /** Why the job's MCP tools were not pre-approved; shown on the job page (issue #292). */
  mcpWarning?: string;
  createdAt: number;
  statusSince: number;
  lastActivity: number;
  /** A pause is waiting for the agent's handoff note. */
  pauseRequestedAt?: number;
  workdir?: string;
  repo?: string;
  base?: string;
  /** The done or cancelled job this one continues (its id). */
  continuedFrom?: string;
  runtime?: string;
  /** The provider connection of a job without a current agent (R6): its name only. */
  provider?: string;
  /** `acp`: the chat is the only view (no terminal); absent = `terminal`. */
  driver?: 'terminal' | 'acp';
  pack?: string;
  flow?: string;
  /** The flow triage chose for an `auto` job, and why (by the agent or the user). */
  triage?: { pack: string; flow: string; reason: string; by: 'agent' | 'user' | 'autonomy' };
  stage?: string;
  /** Stages entered, in order; earlier ones missing were skipped. */
  visitedStages?: string[];
  gate?: Gate;
  /** The repository has no `origin`: the ship step stopped without a pull request. */
  noOrigin?: boolean;
  tasks?: Task[];
  commits?: Commit[];
  prUrl?: string;
  /** A pending update of the repo's AGENTS.md (spec §16.6). */
  memoryProposal?: { file: string; reason: string; at: number };
  agentMemoryProposal?: { file: string; reason: string; at: number };
  /** Offer to save this job's setup as an agent (R30); never for a job with an agent. */
  suggestion?: { reason: string; at: number; dismissed: boolean };
  /** What the job proposes for that agent (R31). */
  agentDraft?: { name: string; description: string; instructions: string; at: number };
  /** What the last poll of the pull request found (R-303). */
  prState?: 'open' | 'merged' | 'closed';
  prCi?: 'pending' | 'failing' | 'passing';
  prConflict?: boolean;
  prPolledAt?: number;
  prChecks?: PrCheck[];
  prReviewers?: PrReviewer[];
  /** Merges without conflicts (from the host, or worked out in the worktree when it does not say). */
  prMergeable?: 'yes' | 'no' | 'unknown';
  prBase?: string;
  lastMessage?: string;
  /** Options the question it waits on offers as text; absent when none. */
  choices?: TextQuestion[];
  /** Why the daemon blocked the agent (`git access`). */
  blockReason?: string;
  nextPrompt?: string;
  /** What xherd may approve by itself (R-109). */
  autonomy?: 'ask' | 'important' | 'never';
  /** Tool permissions (R-002a); missing on agents created before it existed. */
  permissionMode?: import('./modes').PermissionMode;
  /** Model the runtime is launched with; missing = the runtime's own default. */
  model?: string;
  /** An Ask session held open (#121): the agent stays live until Finish. */
  askHold?: { at: number; wasWatching: boolean };
  /** When the worktree folder was removed (#123); the branch stays. */
  worktreeRemovedAt?: number;
  /** The open gate is one autonomy will approve at the next stop (R4): it does not wait for you. */
  autoApprovePending?: boolean;
  /** The saved agent it started from (R12): a snapshot, so later edits do not change it. */
  agents?: Record<string, JobAgent>;
  /** The agent each stage of the workflow runs with, and whether its gate always waits for you (D26). */
  stageAgents?: Record<string, StageAgent>;
  /** Stages whose gate documents a fresh-context reader checks first, copied when the job was created. */
  freshChecks?: string[];
  /** The agent for stages with no assignment. */
  defaultAgent?: string;
  /** The agent the running session uses: a key of `agents`. */
  currentAgent?: string;
  /** An agent attached to a running job: stage assignments never switch it. */
  pinned?: boolean;
  /** Values the repo profile lowered (R12a). */
  lowered?: Lowered[];
  /** Commands the job registered or copied from the repo profile (job actions R1, R19). */
  actions?: JobAction[];
  /** The "save actions to the repo profile" card was dismissed (R23). */
  actionsCardDismissed?: boolean;
  /** First port of the job's block (`XHERD_PORT_BASE`). */
  portBase?: number;
  /** Permission requests and questions waiting for an answer (#202). */
  waiting?: Waiting[];
}

/** What an action is; `cwd` is relative to the worktree, `''` is the root. */
export interface ActionDef {
  id: string;
  label: string;
  description: string;
  run: string;
  cwd: string;
  kind: 'service' | 'task';
  icon: string;
}
export type ActionState = 'running' | 'exited' | 'stopped' | 'lost';
export interface ActionRun { startedAt: number; endedAt?: number; state: ActionState; exit?: number }
/** `approved` is set when the user allowed the current command; a changed `run` or `cwd` clears it. */
export interface JobAction {
  def: ActionDef;
  source: 'job' | 'profile' | 'detected';
  approved?: string;
  last?: ActionRun;
  succeeded: boolean;
}
/** `GET /jobs/{id}/actions`. */
export interface ActionsView { actions: JobAction[]; portBase?: number; saveOffer: string[]; hasProfile: boolean }

/** `label`: the pack's own name for the stage ("Fix"), when it sets one. */
export interface StageInfo { id: string; role: Role; class: string; gate: boolean; label?: string }
/** `source`: the plugin that provides the pack (absent for the built-in); `selectable`: a job can start on it. */
export interface FlowInfo { pack: string; flow: string; stages: StageInfo[]; source?: string | null; selectable?: boolean; /** What the flow is for (triage reads it to pick). */ description?: string | null }

export interface PluginInfo {
  name: string;
  kind: string;
  version: string;
  label?: string;
  builtin: boolean;
  description?: string;
  settings: PluginSetting[];
  /** Switched on (read live from the saved config). */
  enabled: boolean;
  /** Not yet run against the real thing: the UI says so. */
  experimental?: boolean;
  /** Has an interactive login; its status is the check `plugin:<name>:login`. */
  login: boolean;
  /** A runtime plugin that takes a model; its suggestions come from `GET /runtimes/{name}/models`. */
  chooseModel?: boolean;
  /** A runtime's own model for each agent tier (its manifest); Settings' `runtimeTierModels` override it. */
  tierModels?: Partial<Record<Tier, string>>;
  /** A runtime with a chat view (#202), and its slash commands by pack name. */
  chat?: boolean;
  /** A runtime that can be driven over ACP (`data.acp`): the job has a chat and no terminal. */
  acp?: boolean;
  slashCommands?: Record<string, string[]>;
  /** A Herd view plugin: its page, served at `/api/v1/plugins/{name}/view/{entry}`. */
  view?: { entry: string };
  /** Where an installed external plugin came from; absent for built-ins and plugins copied by hand. */
  source?: PluginSource;
}

/** The recorded source of an installed plugin (`xherd plugin install`). */
export interface PluginSource {
  url: string;
  ref?: string | null;
  path?: string | null;
  sha?: string | null;
  digest?: string | null;
  installedAt?: string | null;
  updatedAt?: string | null;
}

/** `GET /plugins`. */
export interface PluginsList {
  plugins: { name: string; kind: string; version: string; builtin: boolean; source?: PluginSource }[];
  /** The loaded plugins differ from those on disk: restart xherd. */
  restartNeeded: boolean;
  /** `false` when `XHERD_PLUGIN_INSTALL=off`: only removing works. */
  installEnabled: boolean;
}

/** One plugin of the catalogue (`GET /plugins/catalog`). Its text is untrusted: show it as plain text. */
export interface CatalogEntry {
  name: string;
  owner: string;
  description?: string;
  url: string;
  ref?: string;
  path?: string;
  kind?: string;
  stars?: number;
  pushedAt?: string;
  /** The configured source that listed it. */
  source: string;
  /** Installed plugins that come from this entry. */
  installed: string[];
}

export interface CatalogSource {
  source: string;
  /** Milliseconds since the epoch; `null` when it never succeeded. */
  fetchedAt: number | null;
  error?: string;
  /** Index entries left out because they were not valid. */
  skipped?: number;
}

export interface PluginCatalog { entries: CatalogEntry[]; sources: CatalogSource[] }

/** `POST /plugins/preview`: what a source holds, found without running any of its code. */
export interface PluginPreview {
  url: string;
  ref?: string | null;
  /** The sub-folder with the manifest; absent at the repository root or when `choices` is set. */
  path?: string | null;
  /** The commit the ref resolved to. */
  sha: string;
  /** Several plugins in the repository: send one `path` back. */
  choices?: PluginChoice[];
  // The plugin itself (absent while `choices` asks for a path).
  name?: string;
  kind?: string;
  version?: string;
  label?: string;
  description?: string;
  minXherdVersion?: string | null;
  compatible?: boolean;
  /** Install sends this back; a different content is refused (`changed_since_preview`). */
  digest?: string;
  files?: number;
  bytes?: number;
  /** The plugin takes the place of a built-in or an installed one. */
  replaces?: 'builtin' | 'external' | null;
  settings?: { key: string; label: string; secret: boolean; required: boolean }[];
  /** Every command the plugin declares. */
  runs?: { what: string; argv: string[] }[];
  warning?: string;
  /** A flow plugin: what it brings (R5). */
  flow?: FlowPluginPreview;
}

export interface FlowPluginPreview {
  pack: string;
  memoryNote: 'required' | 'off' | string;
  flows: { flow: string; stages: { id: string; role: Role; class: string; gate: boolean }[] }[];
  agents: PluginAgentPreview[];
  /** Saved agents of this plugin that the new version no longer has. */
  archived: string[];
  assignments: { flow: string; stage: string; agent: string; human: boolean }[];
  assignmentChanges: { flow: string; stage: string; from: string; to: string | null }[];
  files: { runtime: string; paths: string[] }[];
  inUseBy: string | null;
}

export interface PluginAgentPreview {
  name: string;
  savedName: string;
  state: 'new' | 'taken' | 'reclaimed' | 'overwritten' | 'unchanged';
  risky: string[];
  issues: string[];
}

export interface PluginChoice { path: string; name: string; kind?: string | null; error?: string }

/** `POST /plugins/{name}/update` without a digest. */
export interface PluginUpdatePreview extends PluginPreview {
  installed: { url: string; ref?: string | null; path?: string | null; sha?: string | null; version?: string | null; digest?: string | null };
  /** Unified diff of the installed manifest against the new one; empty when equal. */
  manifestDiff: string;
}

/** `POST /plugins/install` and `POST /plugins/{name}/update` with a digest. */
export interface InstalledPlugin {
  name: string;
  kind?: string;
  version: string;
  url: string;
  ref?: string | null;
  path?: string | null;
  sha: string;
  digest: string;
  /** Update only. */
  previousSha?: string | null;
}

export interface ModelSuggestion { id: string; label?: string; tier?: string }

export interface PluginSetting {
  key: string;
  label: string;
  type: string;
  default?: unknown;
  secret: boolean;
  required: boolean;
}

export interface AgentEvent { id: number; kind: string; payload: unknown; at: number }

export interface AppState {
  version: string;
  /** Release tag, or `<tag>+<commits>.<hash>` in development. */
  buildVersion: string;
  platform: string;
  config: Record<string, unknown>;
  jobs: Job[];
  agents: AgentView[];
  plugins: PluginInfo[];
  /** Link rules of the enabled tracker plugins. */
  trackerLinks: { plugin: string; pattern: string; url: string }[];
  brokenPlugins: { name: string; dir: string; error: string }[];
  flows: FlowInfo[];
  /** Running in the xherd container. */
  sandbox: boolean;
}

export interface DiffAnswer {
  job: string;
  head: string;
  commit?: Commit;
  view?: 'uncommitted' | 'branch' | 'commit' | 'yours';
  branch?: string;
  files: string[];
  others: string[];
  diff: string;
}

/** One file of "Your changes" (#296); `new`: written after the job last stopped. */
export interface YourChange {
  path: string;
  status: 'added' | 'modified' | 'deleted' | 'conflicted';
  new: boolean;
}

/** `GET /jobs/:id/changes`. */
export interface ChangesAnswer {
  job: string;
  merging: boolean;
  files: YourChange[];
}

/** `GET /jobs/:id/diff/source`: the new side of one file of a diff. */
export interface DiffSource {
  path: string;
  rev: string;
  text: string;
}

export interface Check {
  id: string;
  group: 'system' | 'plugins' | 'runtime' | 'security' | 'providers';
  label: string;
  required: boolean;
  ok: boolean;
  detail: string;
  /** The plugin's CLI is being installed or updated: no fix is offered meanwhile. */
  installing?: boolean;
  fix?:
    | { kind: 'command'; text: string }
    | { kind: 'action'; label: string }
    | { kind: 'review'; label: string }
    | { kind: 'session'; label: string; explain: string; terminal: string };
}

/** A pack file waiting for a decision (`GET /install/review`): edited or obsolete. */
export interface PackFile {
  pack: string;
  runtime: string;
  path: string;
  state: 'edited' | 'obsolete';
  /** Obsolete only: on disk and different from what xherd recorded. */
  edited: boolean;
}

export type PackChoiceValue = 'use-new' | 'keep-mine' | 'remove' | 'keep';

/** One decision of `POST /install/resolve`. */
export interface PackChoice {
  /** Absent means the built-in pack. */
  pack?: string;
  runtime: string;
  path: string;
  choice: PackChoiceValue;
}

export interface ConfigView {
  config: Record<string, unknown>;
  running: Record<string, unknown>;
  restartNeeded: boolean;
}

/** `POST /jobs/{id}/files`: the absolute paths the files were stored under. */
export interface UploadResult {
  paths: string[];
}

export type CheckFix = NonNullable<Check['fix']>;

export interface GitHost {
  host: string;
  protocols: ('https' | 'ssh')[];
  credential: 'none' | 'provider' | 'xherd';
  /** The git provider plugin; absent = the one claiming the host name. */
  provider?: string;
  username?: string;
  caFile?: string;
  preferHttps: boolean;
  preferSsh: boolean;
  /** A token is stored in secrets.json (never sent). */
  hasToken?: boolean;
  /** The plugin this implicit row comes from; never saved. */
  from?: string;
}

export interface GitProvider {
  name: string;
  /** Host name patterns it claims (`*` = any run of characters). */
  hosts: string[];
  /** It supplies a git credential helper / a browser login. */
  helper: boolean;
  login: boolean;
  /** Its manifest maps the API user to an account (`GET /git/account`). */
  account: boolean;
}

/** `GET /git/account?host=…`: the account the host's provider token belongs to. */
export interface GitAccount {
  host: string;
  provider: string;
  login: string;
  /** Empty when the account has none. */
  name: string;
  email: string;
}

/** `POST /git/import`: what xherd can take from a gitconfig; nothing is saved. */
export interface GitImport {
  source: 'global' | 'mounted' | 'pasted' | 'none';
  identity: { name: string; email: string } | null;
  /** `from` is the gitconfig file the rule came from. */
  rules: { scope: string; name: string; email: string; from: string }[];
  /** `from` is the gitconfig file here, not a plugin: drop it before using the row. */
  hosts: (GitHost & { from: string })[];
  skipped: { item: string; reason: string }[];
  /** Natively, whether the global gitconfig includes xherd's managed file. */
  includesManaged: boolean | null;
}

export interface GitHostsView {
  hosts: GitHost[];
  providers: GitProvider[];
  sandbox: boolean;
  gitconfig: string | null;
}

export interface GitFinding {
  id: string;
  label: string;
  ok: boolean;
  detail: string;
  fix?: CheckFix;
}

/** Settings → Open in, as saved in `config.json` (schema 3). */
export interface OpenInConfig {
  hidden?: string[];
  terminal?: string;
  links?: { id: string; label: string; url: string }[];
  droppedCommands?: string[];
}

/** What the terminal handler's installer reported (`<data>/terminal-handler.json`). */
export interface HandlerRecord {
  version: number;
  xherd: string;
  os: string;
  terminals: string[];
  root: string;
  at: number;
}

/** `GET /open-in`. */
export interface OpenInView {
  links: { id: string; label: string }[];
  native: boolean;
  /** Name of this computer's file manager (Finder, File Explorer, Files). */
  filesLabel: string;
  handler: { shipped: number; installed: HandlerRecord | null; updateAvailable: boolean; rootChanged: boolean };
}

/** `GET /skills` row (R25). */
export interface SkillInfo {
  name: string;
  description: string;
  files: number;
  bytes: number;
  sha256: string;
  /** Names of the agents that list it. */
  usedBy: string[];
}

/** `GET /skills/{name}`. */
export interface SkillDetail extends SkillInfo {
  fileList: { path: string; bytes: number }[];
  /** The text of SKILL.md. */
  text: string;
}

/** One stage of a workflow as `GET /flows` shows it (D26, R35): the agent it
 *  resolves to (its assignment, else the stage before's) and why it cannot run. */
export interface FlowStageView {
  id: string;
  label?: string;
  role: Role;
  class: string;
  command?: string;
  /** The stage has an assignment row of its own. */
  assigned: boolean;
  human: boolean;
  agentId?: string;
  agent?: string;
  /** The agent xherd ships for the stage (built-in flows only). */
  builtInAgent?: string;
  broken?: string;
  /** A fresh-context reader checks this stage's documents before its gate. */
  freshCheck: boolean;
  /** The stage may have the check (a spec or design stage with a documents gate). */
  freshCheckAllowed: boolean;
}
export interface FlowView { pack: string; flow: string; stages: FlowStageView[]; source?: string | null; description?: string | null }
/** A row of `PUT /flows/{pack}/{flow}/assignments`. */
export interface AssignmentRow { stage: string; agentId: string; human: boolean }

// Chat view (#202): mirrors `xherd_core::chat` and `Job.waiting`.

export type ToolStatus = 'running' | 'ok' | 'error';
export type PlanStatus = 'pending' | 'in-progress' | 'completed';
export type PermOption = 'allow' | 'allow-always' | 'deny';
export type AnsweredFrom = 'chat' | 'inbox' | 'terminal' | 'cli';

/** How a permission or question card ended. */
export type Resolution =
  | { state: 'waiting' }
  | { state: 'answered'; answer: string; from: AnsweredFrom }
  | { state: 'in-terminal' }
  | { state: 'timed-out' }
  | { state: 'lost' }
  | { state: 'session-ended' };

export interface QuestionOption { label: string; description: string }
export interface ChatQuestion { question: string; header: string; multiSelect: boolean; options: QuestionOption[] }
export interface PlanItem { text: string; status: PlanStatus }

export type ChatBody =
  | { kind: 'user'; text: string; source: 'user' | 'xherd' }
  | { kind: 'assistant'; text: string }
  | { kind: 'tool'; id: string; name: string; summary: string; status: ToolStatus; result?: string; path?: string }
  | { kind: 'plan'; items: PlanItem[] }
  | { kind: 'status'; state: 'working' | 'idle' | 'blocked' }
  | { kind: 'notice'; notice: 'new-session' | 'resume' | 'ask' | 'compaction' | 'needs-terminal'; text: string }
  | ({ kind: 'permission'; id: string; tool: string; summary: string; options: PermOption[]; state: Resolution })
  | ({ kind: 'question'; id: string; questions: ChatQuestion[]; answerable: boolean; state: Resolution })
  | { kind: 'unknown'; raw: string };

/** One entry of a job's chat log (`/ws/chat/{id}`). `agent` is the short name
 * of the saved agent its session started with. */
export type ChatEvent = { seq: number; at: number; session?: string; agent?: string } & ChatBody;

/** A permission request or question waiting for an answer (`Job.waiting`). */
export interface Waiting {
  id: string;
  kind: 'permission' | 'question';
  since: number;
  tool?: string;
  summary: string;
  options?: PermOption[];
  questions?: ChatQuestion[];
  answerable: boolean;
}

/** One day of `GET /usage`: tokens of every job that day (UTC). */
export interface UsageDay { day: string; tokens: number }

/** `GET /usage?days=N` (R3): N days ending today, oldest first, zero-filled. */
export interface UsageReport {
  days: UsageDay[];
  total: number;
  today: number;
  /** `dailyTokenBudget`; 0 means no budget. */
  dailyBudget: number;
  /** Top ten by tokens; `lifetime` is `null` once the job is deleted. */
  jobs: { name: string; tokens: number; share: number; lifetime: number | null }[];
  agents: { id: string; name: string; label: string; tokens: number; share: number }[];
}

/** `ui.jobView` in the config, and a job's own choice in the browser. */
export type JobView = 'chat' | 'terminal';

/** A measured folder: `partial` means at least `bytes` (unreadable parts or the time limit). */
export interface Size { bytes: number; partial: boolean }

/** One job in the storage report (`GET /storage`). */
export interface JobUse {
  job: string;
  name: string;
  status: Status;
  repo: string | null;
  path: string | null;
  /** The worktree is on disk. */
  worktree: boolean;
  /** The worktree only; zero without one. */
  size: Size;
  /** The job's chat and action logs. */
  logs: Size;
  since: number;
  dirty: boolean | null;
  notOnOrigin: number | null;
  noOrigin: boolean | null;
  ended: boolean;
}

export type CleanupKind = 'worktree' | 'delete' | 'folder';
export type CleanupState = 'pending' | 'running' | 'done' | 'failed';
export interface CleanupItem { kind: CleanupKind; target: string; label: string; state: CleanupState; code: string | null; message: string | null }
export interface CleanupRun { startedAt: number; finishedAt: number | null; items: CleanupItem[] }

export interface StorageReport {
  measuredAt: number;
  timedOut: boolean;
  jobs: JobUse[];
  unknown: { repo: string; path: string; size: Size }[];
  data: { root: string; database: Size; backups: Size; chat: Size; actionLogs: Size; other: Size };
  repos: { path: string; size: Size };
  cleanup: CleanupRun | null;
}

/** Model providers (R10): a plugin's fields and what it does for each runtime. Secrets come back as `{ set }` only (R4). */
export interface ProviderField { id: string; label: string; secret: boolean; required: boolean; default: string | null; url: boolean }
export interface ProviderRuntime { env: Record<string, string>; modelEnv: string[]; args: string[]; jsonEnv: Record<string, unknown>; model: string; models: string[]; notes: string }
export interface ProviderPreset { name: string; label: string; description: string; fields: ProviderField[]; runtimes: Record<string, ProviderRuntime>; experimental?: boolean }
export type ProviderStatus = 'ok' | 'missing-values' | 'provider-unavailable';
export interface ProviderConnection {
  name: string;
  provider: string;
  values: Record<string, string>;
  secrets: Record<string, { set: boolean }>;
  status: ProviderStatus;
  usedBy: string[];
}
/** What the provider answered to a test or a model list; `message` is xherd's own text (R-1519, R-1520). */
export type ProviderCheckStatus = 'ok' | 'key-refused' | 'unreachable' | 'unexpected' | 'unsupported';
export interface ProviderTest { status: ProviderCheckStatus; httpStatus?: number; message: string }
export interface ProviderModels { status: ProviderCheckStatus; httpStatus?: number; models: string[]; dropped: number; message: string }
