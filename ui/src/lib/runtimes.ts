// Runtime plugins an agent can be started with (switched on).
import type { PluginInfo } from './types';

export const runtimes = (plugins: PluginInfo[] | undefined): PluginInfo[] =>
  (plugins ?? []).filter((p) => p.kind === 'runtime' && p.enabled);

export const runtimeLabel = (p: PluginInfo): string => `${p.label ?? p.name}${p.experimental ? ' (experimental)' : ''}`;

/** The mark for a plugin known only by name (a profile's, or one switched off). */
export const experimentalMark = (plugins: PluginInfo[] | undefined, name: string): string =>
  plugins?.find((p) => p.name === name)?.experimental ? ' (experimental)' : '';
