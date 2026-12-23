import {
  Component,
  DestroyRef,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, timeout } from 'rxjs';
import { OwnerSession } from './owner-session';
import {
  OwnerPasswordIssue,
  ownerPasswordIssue,
  validOwnerCredentials,
} from './owner-session-policy';

@Component({
  selector: 'app-owner-login',
  templateUrl: './owner-login.html',
  styleUrl: './owner-login.scss',
})
export class OwnerLogin {
  readonly navigation = input.required<number>();
  readonly accessError = input('');
  readonly notice = input('');
  protected readonly owner = inject(OwnerSession);
  private readonly http = inject(HttpClient);
  private readonly destroy = inject(DestroyRef);
  private attempt = 0;
  private submitting = false;
  protected readonly state = signal<'checking' | 'register' | 'login' | 'unsupported' | 'error'>(
    'checking',
  );
  protected readonly busy = signal(false);
  protected readonly message = signal('');
  protected readonly passwordTouched = signal(false);
  protected readonly confirmationTouched = signal(false);
  protected readonly passwordIssue = signal<OwnerPasswordIssue>('required');
  protected readonly confirmationIssue = signal<'required' | 'mismatch' | null>('required');
  protected readonly passwordError = computed(() => {
    switch (this.passwordIssue()) {
      case 'required':
        return 'Введите пароль.';
      case 'short':
        return 'Пароль должен содержать не менее 12 символов.';
      case 'long':
        return 'Пароль должен содержать не более 128 символов.';
      case 'bytes':
        return 'Пароль должен занимать не более 512 байт UTF-8.';
      default:
        return '';
    }
  });
  protected readonly confirmationError = computed(() =>
    this.confirmationIssue() === 'required' ? 'Повторите пароль.' : 'Пароли не совпадают.',
  );

  protected validatePassword(
    password: HTMLInputElement,
    confirmation: HTMLInputElement,
    field: 'password' | 'confirmation',
  ): void {
    if (field === 'password') this.passwordTouched.set(true);
    else this.confirmationTouched.set(true);
    // Keep only validation codes in component state, never another password copy.
    this.passwordIssue.set(ownerPasswordIssue(password.value));
    this.confirmationIssue.set(
      this.state() !== 'register'
        ? null
        : !confirmation.value
          ? 'required'
          : confirmation.value !== password.value
            ? 'mismatch'
            : null,
    );
  }

  constructor() {
    effect(() => {
      this.navigation();
      untracked(() => void this.loadStatus());
    });
    this.destroy.onDestroy(() => {
      this.attempt++;
    });
  }
  private request<T>(path: string): Promise<T> {
    return firstValueFrom(
      this.http.get<T>(path).pipe(timeout(15000), takeUntilDestroyed(this.destroy)),
    );
  }
  protected async loadStatus(reconciledMessage = ''): Promise<void> {
    const attempt = ++this.attempt;
    const version = this.owner.generation();
    this.busy.set(this.submitting);
    this.state.set('checking');
    this.message.set('');
    try {
      const status = await this.request<{ registered: unknown }>('/admin/auth/status');
      if (attempt !== this.attempt) return;
      if (version !== this.owner.generation()) {
        void this.loadStatus(reconciledMessage);
        return;
      }
      if (typeof status.registered !== 'boolean') throw new Error('Unsupported owner status');
      this.state.set(status.registered ? 'login' : 'register');
      this.message.set(reconciledMessage);
      if (this.owner.currentToken()) await this.verify(attempt);
    } catch (error) {
      if (attempt !== this.attempt) return;
      if (version !== this.owner.generation()) {
        void this.loadStatus(reconciledMessage);
        return;
      }
      this.state.set(
        error instanceof HttpErrorResponse && error.status === 404 ? 'unsupported' : 'error',
      );
      this.message.set(
        this.state() === 'unsupported'
          ? 'Эта версия сервера не поддерживает вход по паролю. Обновите AInbox; старое локальное разрешение не используется.'
          : 'Не удалось проверить состояние аккаунта. Личные данные скрыты; проверьте соединение и повторите проверку.',
      );
    }
  }
  private async verify(attempt: number): Promise<void> {
    const version = this.owner.generation();
    try {
      await this.request<void>('/admin/session');
      if (attempt === this.attempt) this.owner.confirm(version);
    } catch {
      if (attempt !== this.attempt) return;
      if (version === this.owner.generation()) this.owner.clear();
      this.message.set('Сеанс не подтверждён. Введите логин и пароль; личные данные скрыты.');
    }
  }
  protected async submit(
    login: HTMLInputElement,
    password: HTMLInputElement,
    confirmation: HTMLInputElement,
  ): Promise<void> {
    if (
      this.submitting ||
      this.busy() ||
      this.owner.storageError() ||
      !['register', 'login'].includes(this.state())
    )
      return;
    const registering = this.state() === 'register';
    const body = { login: login.value, password: password.value };
    const matches = !registering || password.value === confirmation.value;
    this.message.set('');
    this.validatePassword(password, confirmation, 'password');
    if (registering) this.validatePassword(password, confirmation, 'confirmation');
    if (!validOwnerCredentials(body.login, body.password) || !matches) {
      if (!this.passwordIssue() && matches)
        this.message.set('Логин: 3–64 символа, без пробелов по краям и управляющих символов.');
      return;
    }
    password.value = '';
    confirmation.value = '';
    this.passwordTouched.set(false);
    this.confirmationTouched.set(false);
    const attempt = ++this.attempt;
    const version = this.owner.generation();
    this.submitting = true;
    this.busy.set(true);
    try {
      const receipt: unknown = await firstValueFrom(
        this.http
          .post(`/admin/auth/${registering ? 'register' : 'login'}`, body)
          .pipe(timeout(15000), takeUntilDestroyed(this.destroy)),
      );
      if (attempt !== this.attempt || version !== this.owner.generation()) return;
      if (!this.owner.adopt(receipt, version)) {
        if (registering)
          await this.loadStatus(
            'Сеанс регистрации не подтверждён. Состояние аккаунта запрошено заново; автоматического повтора нет.',
          );
        else this.message.set('Сервер не подтвердил корректный сеанс. Личные данные скрыты.');
        return;
      }
      await this.verify(attempt);
    } catch (error) {
      if (attempt !== this.attempt || version !== this.owner.generation()) return;
      if (registering && error instanceof HttpErrorResponse && error.status === 409) {
        await this.loadStatus('Аккаунт уже создан. Войдите с логином и паролем.');
      } else if (
        registering &&
        !(error instanceof HttpErrorResponse && [400, 401, 403, 429].includes(error.status))
      ) {
        await this.loadStatus(
          'Результат регистрации был неизвестен. Состояние запрошено заново; автоматического повтора регистрации нет.',
        );
      } else if (error instanceof HttpErrorResponse && error.status === 429) {
        const seconds = Number(error.headers.get('Retry-After'));
        this.message.set(
          `Слишком много попыток. Повторите вход через ${Number.isInteger(seconds) && seconds > 0 ? Math.min(seconds, 60) : 60} с.`,
        );
      } else
        this.message.set(
          registering
            ? 'Регистрация не подтверждена. Проверьте поля и подключение к AInbox.'
            : 'Не удалось войти. Проверьте логин и пароль либо соединение с AInbox.',
        );
    } finally {
      this.submitting = false;
      this.busy.set(false);
    }
  }
}
