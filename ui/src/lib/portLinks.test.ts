import { describe, expect, it } from 'vitest';
import { proxyUrl } from './portLinks';

type J = { name: string; portBase: number | null };
const job: J = { name: 'my-job', portBase: 41000 };
const go = (url: string, j: J = job, sandbox = true) => proxyUrl(url, j, sandbox, '4740');

describe('proxyUrl', () => {
  it.each(['localhost', '127.0.0.1', '[::1]', '0.0.0.0'])('rewrites %s', (h) => {
    expect(go(`http://${h}:41003/`)).toBe('http://41003-my-job.localhost:4740/');
  });

  it('keeps path, query and hash', () => {
    expect(go('http://localhost:41000/a/b?x=1&y=2#top')).toBe(
      'http://41000-my-job.localhost:4740/a/b?x=1&y=2#top',
    );
  });

  it('covers the whole block and nothing around it', () => {
    expect(go('http://localhost:41009/')).toContain('41009-my-job');
    expect(go('http://localhost:41010/')).toBe('http://localhost:41010/');
    expect(go('http://localhost:40999/')).toBe('http://localhost:40999/');
    expect(go('http://localhost:4740/')).toBe('http://localhost:4740/');
  });

  it('leaves the URL alone when it cannot or must not be proxied', () => {
    const url = 'http://localhost:41001/';
    expect(go(url, { name: 'my-job', portBase: null })).toBe(url);
    expect(go(url, { name: 'My_Job', portBase: 41000 })).toBe(url);
    expect(go(url, job, false)).toBe(url);
    expect(go('http://example.com:41001/')).toBe('http://example.com:41001/');
    expect(go('https://localhost:41001/')).toBe('https://localhost:41001/');
    expect(go('http://localhost/')).toBe('http://localhost/');
    expect(go('http://u:p@localhost:41001/')).toBe('http://u:p@localhost:41001/');
    expect(go('not a url')).toBe('not a url');
  });

  it('omits the daemon port when the page has none', () => {
    expect(proxyUrl('http://localhost:41001/x', job, true, '')).toBe('http://41001-my-job.localhost/x');
  });
});
