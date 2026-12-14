/** Quote one path for a POSIX shell: single quotes, `'` becomes `'\''` (R7). */
export const shellQuote = (s: string): string => `'${s.replace(/'/g, `'\\''`)}'`;

/** A size for people: bytes under 1 KiB, else KiB or MiB with one decimal. */
export const sizeLabel = (n: number): string =>
  n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / 1024 / 1024).toFixed(1)} MiB`;

/** The limits of `GET /state` config (`uploadMax*`); a missing or bad value means no check on that limit. */
export type UploadLimits = { maxBytes?: number; maxJobBytes?: number; maxFiles?: number };

export const uploadLimits = (config: Record<string, unknown> | undefined): UploadLimits => {
  const num = (k: string) => (typeof config?.[k] === 'number' ? (config[k] as number) : undefined);
  return { maxBytes: num('uploadMaxBytes'), maxJobBytes: num('uploadMaxJobBytes'), maxFiles: num('uploadMaxFiles') };
};

/** Why the files attached to a new job would be refused (the daemon's three limits), or null. */
export function attachedProblem(files: { name: string; size: number }[], l: UploadLimits): string | null {
  if (l.maxFiles !== undefined && files.length > l.maxFiles) return `At most ${l.maxFiles} files.`;
  const big = l.maxBytes === undefined ? undefined : files.find((f) => f.size > l.maxBytes!);
  if (big) return `${big.name} is larger than ${sizeLabel(l.maxBytes!)}.`;
  if (l.maxJobBytes !== undefined && files.reduce((n, f) => n + f.size, 0) > l.maxJobBytes) return `The files may hold at most ${sizeLabel(l.maxJobBytes)} in all.`;
  return null;
}

/** Text to paste into the terminal for stored paths: quoted, space-separated, one trailing space, no newline (R7). */
export const pastePaths = (paths: string[]): string => paths.map((p) => `${shellQuote(p)} `).join('');

/**
 * The files of a drop or paste, without folders: a folder comes through as a
 * file that cannot be read, and the upload fails. Call it inside the event
 * handler, the data is gone after it. `problem` names the folders left out.
 */
export function transferFiles(dt: DataTransfer | null): { files: File[]; problem: string | null } {
  const files: File[] = [];
  const folders: string[] = [];
  const items = [...(dt?.items ?? [])].filter((i) => i.kind === 'file');
  for (const item of items) {
    const entry = item.webkitGetAsEntry?.();
    if (entry?.isDirectory) folders.push(entry.name);
    else {
      const file = item.getAsFile();
      if (file) files.push(file);
    }
  }
  const problem = folders.length ? `Folders cannot be attached (${folders.join(', ')}). Attach the files inside, or a zip of the folder.` : null;
  return { files, problem };
}
