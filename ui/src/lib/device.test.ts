import { describe, expect, it } from 'vitest';
import { DEVICE_JOB_ACTIONS, defaultDeviceName, deviceAllows, pairCodeOf } from './device';

describe('pairCodeOf', () => {
  it('reads the code of a pair route', () => {
    expect(pairCodeOf('/pair/7QX2M9K4TA')).toBe('7QX2M9K4TA');
    expect(pairCodeOf('/pair/7QX2M9K4TA/')).toBe('7QX2M9K4TA');
  });
  it('is undefined for any other path', () => {
    expect(pairCodeOf('/pair')).toBeUndefined();
    expect(pairCodeOf('/pair/')).toBeUndefined();
    expect(pairCodeOf('/pair/a/b')).toBeUndefined();
    expect(pairCodeOf('/inbox')).toBeUndefined();
    expect(pairCodeOf('/pair/%E0%A4%A')).toBeUndefined();
  });
});

describe('defaultDeviceName', () => {
  it('names the platform and the browser', () => {
    const iphone = 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1';
    expect(defaultDeviceName(iphone)).toBe('iPhone Safari');
    const chromeAndroid = 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36';
    expect(defaultDeviceName(chromeAndroid)).toBe('Android Chrome');
    const firefoxMac = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:121.0) Gecko/20100101 Firefox/121.0';
    expect(defaultDeviceName(firefoxMac)).toBe('Mac Firefox');
    const chromeIos = 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/120.0 Mobile/15E148 Safari/604.1';
    expect(defaultDeviceName(chromeIos)).toBe('iPhone Chrome');
  });
  it('falls back to a plain name, within 40 characters', () => {
    expect(defaultDeviceName('')).toBe('My device');
    expect(defaultDeviceName('curl/8.0')).toBe('My device');
    expect(defaultDeviceName('x'.repeat(200)).length).toBeLessThanOrEqual(40);
  });
});

describe('deviceAllows', () => {
  it('offers the Inbox, the Jobs list and a job, New job, the Board and the TODOs', () => {
    for (const p of ['/', '/inbox', '/new', '/board', '/todos', '/jobs/fix-login', '/jobs/fix-login/diff']) expect(deviceAllows(p)).toBe(true);
  });
  it('refuses everything else', () => {
    for (const p of ['/settings', '/new/x', '/agents', '/agents/dev', '/flows', '/skills', '/time', '/setup', '/welcome', '/jobs', '/jobs/']) expect(deviceAllows(p)).toBe(false);
  });
});

describe('DEVICE_JOB_ACTIONS', () => {
  it('is the daemon list', () => {
    expect([...DEVICE_JOB_ACTIONS]).toEqual([
      'send',
      'ask',
      'finish',
      'approve',
      'request-changes',
      'pause',
      'resume',
      'pr-check',
      'resolve-conflicts',
      'fix-checks',
      'push',
      'pick-flow',
      'promote',
      'memory-accept',
      'memory-dismiss',
    ]);
  });
});
