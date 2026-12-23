import { Injectable, signal } from '@angular/core';
import { OWNER_SESSION_KEY, OwnerReceipt, validOwnerReceipt } from './owner-session-policy';

/** No HttpClient dependency: safe for use by the auth interceptor. */
@Injectable({ providedIn: 'root' })
export class OwnerSession {
  readonly generation = signal(0);
  readonly confirmed = signal(false);
  readonly storageError = signal('');
  private receipt: OwnerReceipt | null = null;
  private expiryTimer: ReturnType<typeof setTimeout> | undefined;

  constructor() {
    try {
      const raw = sessionStorage.getItem(OWNER_SESSION_KEY);
      if (raw) {
        let value: unknown;
        try {
          value = JSON.parse(raw);
        } catch {
          value = null;
        }
        if (validOwnerReceipt(value)) {
          this.receipt = value;
          this.scheduleExpiry();
        } else sessionStorage.removeItem(OWNER_SESSION_KEY);
      }
      // Check write availability before enabling any credential submission.
      if (this.receipt) sessionStorage.setItem(OWNER_SESSION_KEY, JSON.stringify(this.receipt));
      else {
        sessionStorage.setItem(OWNER_SESSION_KEY, '');
        sessionStorage.removeItem(OWNER_SESSION_KEY);
      }
    } catch {
      this.storageFailed();
    }
  }

  private storageFailed(): void {
    this.receipt = null;
    clearTimeout(this.expiryTimer);
    this.confirmed.set(false);
    this.generation.update((value) => value + 1);
    this.storageError.set(
      'Хранилище вкладки недоступно. Разрешите sessionStorage для этого сайта и обновите страницу. Вход без него отключён.',
    );
  }

  currentToken(): string | null {
    if (this.storageError() || !this.receipt) return null;
    try {
      const raw = sessionStorage.getItem(OWNER_SESSION_KEY);
      let value: unknown;
      try {
        value = raw ? JSON.parse(raw) : null;
      } catch {
        value = null;
      }
      if (
        !validOwnerReceipt(value) ||
        value.sessionToken !== this.receipt.sessionToken ||
        value.expiresAtMillis !== this.receipt.expiresAtMillis
      ) {
        this.clear();
        return null;
      }
      return this.receipt.sessionToken;
    } catch {
      this.storageFailed();
      return null;
    }
  }

  adopt(value: unknown, expected: number): boolean {
    if (expected !== this.generation() || this.storageError() || !validOwnerReceipt(value))
      return false;
    try {
      sessionStorage.setItem(OWNER_SESSION_KEY, JSON.stringify(value));
      this.receipt = value;
      this.confirmed.set(false);
      this.generation.update((version) => version + 1);
      this.scheduleExpiry();
      return true;
    } catch {
      this.storageFailed();
      return false;
    }
  }

  confirm(expected: number): boolean {
    if (expected !== this.generation() || !this.currentToken()) return false;
    this.confirmed.set(true);
    return true;
  }

  clear(): void {
    this.receipt = null;
    clearTimeout(this.expiryTimer);
    this.confirmed.set(false);
    this.generation.update((version) => version + 1);
    try {
      sessionStorage.removeItem(OWNER_SESSION_KEY);
    } catch {
      this.storageFailed();
    }
  }

  private scheduleExpiry(): void {
    clearTimeout(this.expiryTimer);
    if (!this.receipt) return;
    const version = this.generation();
    this.expiryTimer = setTimeout(
      () => {
        if (this.generation() === version) this.clear();
      },
      Math.max(0, this.receipt.expiresAtMillis - Date.now()),
    );
  }
}
