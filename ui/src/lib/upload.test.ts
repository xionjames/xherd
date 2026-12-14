import { describe, expect, it } from 'vitest';
import { attachedProblem, pastePaths, shellQuote, sizeLabel, transferFiles, uploadLimits } from './upload';

describe('attachedProblem', () => {
  const l = { maxBytes: 100, maxJobBytes: 150, maxFiles: 2 };
  it('accepts files inside every limit', () => {
    expect(attachedProblem([{ name: 'a', size: 100 }, { name: 'b', size: 50 }], l)).toBeNull();
  });
  it('names the limit that is passed', () => {
    expect(attachedProblem([{ name: 'a', size: 1 }, { name: 'b', size: 1 }, { name: 'c', size: 1 }], l)).toMatch(/At most 2/);
    expect(attachedProblem([{ name: 'big.bin', size: 101 }], l)).toMatch(/big\.bin is larger/);
    expect(attachedProblem([{ name: 'a', size: 100 }, { name: 'b', size: 100 }], l)).toMatch(/in all/);
  });
  it('checks nothing without limits', () => {
    expect(attachedProblem([{ name: 'a', size: 1e12 }], uploadLimits({}))).toBeNull();
  });
});

describe('sizeLabel', () => {
  it('uses B, KiB and MiB', () => {
    expect(sizeLabel(512)).toBe('512 B');
    expect(sizeLabel(1536)).toBe('1.5 KiB');
    expect(sizeLabel(5 * 1024 * 1024)).toBe('5.0 MiB');
  });
});

describe('shellQuote', () => {
  it('wraps a plain path in single quotes', () => {
    expect(shellQuote('/w/.xherd/uploads/shot.png')).toBe("'/w/.xherd/uploads/shot.png'");
  });

  it('closes, escapes and reopens around a single quote', () => {
    expect(shellQuote("it's")).toBe("'it'\\''s'");
  });

  it('keeps spaces, dollars and backticks inert', () => {
    expect(shellQuote('/a b/$HOME/`x`')).toBe("'/a b/$HOME/`x`'");
  });
});

describe('pastePaths', () => {
  it('quotes each path, separates with a space and ends with one space', () => {
    expect(pastePaths(['/w/a.png', "/w/b'c.png"])).toBe("'/w/a.png' '/w/b'\\''c.png' ");
  });

  it('never ends with a newline', () => {
    expect(pastePaths(['/w/a\nb.png'])).not.toMatch(/\n$/);
    expect(pastePaths(['/w/a.png'])).toBe("'/w/a.png' ");
  });

  it('gives an empty string for no paths', () => {
    expect(pastePaths([])).toBe('');
  });
});

describe('transferFiles', () => {
  const item = (name: string, isDirectory: boolean) => ({
    kind: 'file',
    webkitGetAsEntry: () => ({ name, isDirectory }),
    getAsFile: () => ({ name }),
  });
  const dt = (...items: unknown[]) => ({ items }) as unknown as DataTransfer;

  it('keeps files and names the folders left out', () => {
    const r = transferFiles(dt(item('a.png', false), item('src', true), { kind: 'string' }));
    expect(r.files.map((f) => f.name)).toEqual(['a.png']);
    expect(r.problem).toMatch(/\(src\)/);
  });
  it('has no problem without folders', () => {
    expect(transferFiles(dt(item('a.png', false))).problem).toBeNull();
    expect(transferFiles(null)).toEqual({ files: [], problem: null });
  });
});
