import { describe, expect, it } from 'vitest';
import { hashOfOpen, keyBytes, pushBlock } from './push';

const ok = { secure: true, serviceWorker: true, pushManager: true, notification: true, permission: 'default' as const, ios: false, standalone: false };

describe('keyBytes', () => {
  it('decodes a base64url key without padding', () => {
    expect([...keyBytes('BAEC_-4')]).toEqual([4, 1, 2, 255, 238]);
  });
  it('is empty for a bad key', () => {
    expect(keyBytes('***').length).toBe(0);
  });
});

describe('pushBlock', () => {
  it('is null when push can be turned on', () => {
    expect(pushBlock(ok)).toBeNull();
  });
  it('names the first reason: insecure page, then missing support, then denied', () => {
    expect(pushBlock({ ...ok, secure: false, serviceWorker: false })).toBe('insecure');
    expect(pushBlock({ ...ok, pushManager: false })).toBe('unsupported');
    expect(pushBlock({ ...ok, serviceWorker: false })).toBe('unsupported');
    expect(pushBlock({ ...ok, permission: 'denied' })).toBe('denied');
  });
  it('asks an iPhone to install the app first', () => {
    expect(pushBlock({ ...ok, ios: true, pushManager: false })).toBe('install');
    expect(pushBlock({ ...ok, ios: true, standalone: true })).toBeNull();
  });
});

describe('hashOfOpen', () => {
  it('takes the hash of a same-origin link', () => {
    expect(hashOfOpen('/#/inbox?item=j:fix-x')).toBe('#/inbox?item=j:fix-x');
    expect(hashOfOpen('/#/todos')).toBe('#/todos');
  });
  it('refuses anything else', () => {
    expect(hashOfOpen('https://evil.example/#/inbox')).toBeNull();
    expect(hashOfOpen('/')).toBeNull();
    expect(hashOfOpen(42)).toBeNull();
    expect(hashOfOpen('/#//evil')).toBe('#//evil');
  });
});
