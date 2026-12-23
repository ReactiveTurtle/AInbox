export interface OwnerReceipt {
  sessionToken: string;
  expiresAtMillis: number;
}
export const OWNER_SESSION_KEY = 'ainbox.owner.session';
export const validOwnerToken = (value: unknown): value is string =>
  typeof value === 'string' && /^ainbox_[0-9a-f]{64}$/.test(value);

export function validOwnerReceipt(value: unknown, now = Date.now()): value is OwnerReceipt {
  if (!value || typeof value !== 'object') return false;
  const receipt = value as Record<string, unknown>;
  return (
    Object.keys(receipt).length === 2 &&
    validOwnerToken(receipt['sessionToken']) &&
    Number.isSafeInteger(receipt['expiresAtMillis']) &&
    (receipt['expiresAtMillis'] as number) > now &&
    (receipt['expiresAtMillis'] as number) <= now + 12 * 60 * 60_000 + 10_000
  );
}

export function ownerAdminUrl(raw: string, origin: string): URL | null {
  try {
    const url = new URL(raw, origin);
    return url.origin === origin &&
      !url.username &&
      !url.password &&
      url.pathname.startsWith('/admin/')
      ? url
      : null;
  } catch {
    return null;
  }
}

export type OwnerPasswordIssue = 'required' | 'short' | 'long' | 'bytes' | null;

export function ownerPasswordIssue(password: string): OwnerPasswordIssue {
  const length = [...password].length;
  if (length === 0) return 'required';
  if (length < 12) return 'short';
  if (length > 128) return 'long';
  if (new TextEncoder().encode(password).length > 512) return 'bytes';
  return null;
}

export function validOwnerCredentials(login: string, password: string): boolean {
  return (
    [...login].length >= 3 &&
    [...login].length <= 64 &&
    !/^\p{White_Space}|\p{White_Space}$/u.test(login) &&
    !/\p{Cc}/u.test(login) &&
    ownerPasswordIssue(password) === null
  );
}
