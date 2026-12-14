import { Component, DestroyRef, computed, inject, signal } from '@angular/core';
import { DatePipe } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, fromEvent, timer, timeout } from 'rxjs';

interface Grant {
  inbox: string;
  canMarkRead: boolean;
}
interface Source {
  id: number;
  name: string;
}
interface Inbox {
  inbox: string;
  sources: Source[];
}
interface Client {
  id: number;
  name: string;
  createdAtMillis: number;
  revokedAtMillis: number | null;
  grants: Grant[];
}
interface NewKey {
  id: number;
  token: string;
}

@Component({
  selector: 'app-root',
  imports: [DatePipe],
  templateUrl: './consumer-access.html',
  styleUrl: './consumer-access.scss',
})
export class ConsumerAccess {
  private readonly http = inject(HttpClient);
  private readonly destroy = inject(DestroyRef);
  private generation = 0;
  private creating = false;
  private creationId: string | undefined;
  protected readonly locked = signal(true);
  protected readonly loading = signal(false);
  protected readonly busy = signal(false);
  protected readonly available = signal(false);
  protected readonly error = signal('');
  protected readonly notice = signal('');
  protected readonly clients = signal<Client[]>([]);
  protected readonly inboxes = signal<Inbox[]>([]);
  protected readonly name = signal('');
  protected readonly grants = signal<Grant[]>([]);
  protected readonly editing = signal<number | null>(null);
  protected readonly key = signal<NewKey | null>(null);
  protected readonly confirmingRevoke = signal<number | null>(null);
  protected readonly creationUnknown = signal(false);
  protected readonly unknownReviewed = signal(false);
  protected readonly origin = window.location.origin;
  protected readonly choices = computed(() => {
    const catalog = this.inboxes();
    return [
      ...catalog,
      ...this.grants()
        .filter((g) => !catalog.some((i) => i.inbox === g.inbox))
        .map((g) => ({ inbox: g.inbox, sources: [] })),
    ];
  });
  protected readonly disabled = computed(() => this.loading() || this.busy() || !this.available());

  constructor() {
    fromEvent(window, 'pagehide')
      .pipe(takeUntilDestroyed(this.destroy))
      .subscribe(() => this.key.set(null));
    fromEvent(window, 'focus')
      .pipe(takeUntilDestroyed(this.destroy))
      .subscribe(() => void this.checkSession());
    timer(15000, 15000)
      .pipe(takeUntilDestroyed(this.destroy))
      .subscribe(() => void this.checkSession());
    this.destroy.onDestroy(() => this.hide());
    void this.refresh();
  }
  private get<T>(path: string): Promise<T> {
    return firstValueFrom(
      this.http.get<T>(path).pipe(timeout(15000), takeUntilDestroyed(this.destroy)),
    );
  }
  private write<T>(
    method: 'POST' | 'PUT',
    path: string,
    body: unknown,
    creationId?: string,
  ): Promise<T> {
    return firstValueFrom(
      this.http
        .request<T>(method, path, {
          body,
          headers: {
            'X-AInbox-Admin': '1',
            ...(creationId ? { 'Idempotency-Key': creationId } : {}),
          },
        })
        .pipe(timeout(15000), takeUntilDestroyed(this.destroy)),
    );
  }
  private hide(): void {
    if (this.creating) {
      this.creationUnknown.set(true);
      this.unknownReviewed.set(false);
    }
    this.generation++;
    this.locked.set(true);
    this.available.set(false);
    this.key.set(null);
    this.clients.set([]);
    this.inboxes.set([]);
    this.grants.set([]);
    this.name.set('');
    this.editing.set(null);
    this.confirmingRevoke.set(null);
    this.notice.set('');
    this.loading.set(false);
    this.busy.set(false);
  }
  private denied(error: unknown): boolean {
    return error instanceof HttpErrorResponse && [401, 403].includes(error.status);
  }
  private async checkSession(): Promise<void> {
    if (this.locked()) return;
    const generation = this.generation;
    try {
      await this.get('/admin/session');
    } catch (error) {
      if (generation !== this.generation) return;
      this.hide();
      this.error.set(
        this.denied(error)
          ? 'Локальное разрешение истекло или отозвано. Данные и ключ скрыты.'
          : 'Не удалось подтвердить локальный доступ. Данные и ключ скрыты; проверьте соединение.',
      );
    }
  }
  protected async refresh(preserveError = false): Promise<void> {
    if (this.loading() || this.busy()) return;
    const generation = ++this.generation;
    this.loading.set(true);
    if (!preserveError) this.error.set('');
    this.available.set(false);
    try {
      await this.get('/admin/session');
      const [inboxes, clients] = await Promise.all([
        this.get<Inbox[]>('/admin/consumer-inboxes'),
        this.get<Client[]>('/admin/consumers'),
      ]);
      if (generation !== this.generation) return;
      this.inboxes.set(inboxes);
      this.clients.set(clients);
      this.available.set(true);
      this.locked.set(false);
      if (this.creationUnknown()) this.unknownReviewed.set(true);
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) this.hide();
      else {
        this.clients.set([]);
        this.inboxes.set([]);
      }
      this.error.set(
        error instanceof HttpErrorResponse && error.status === 404
          ? 'У этого экземпляра нет API управления consumer-ключами. Нужен новый SQLite core; старый API не используется как замена.'
          : this.denied(error)
            ? 'Для управления ключами разрешите локальный доступ.'
            : 'Не удалось загрузить доступы. Это не пустой список; повторите проверку.',
      );
    } finally {
      if (generation === this.generation) this.loading.set(false);
    }
  }
  protected selected(inbox: string): boolean {
    return this.grants().some((g) => g.inbox === inbox);
  }
  protected canMarkRead(inbox: string): boolean {
    return this.grants().some((g) => g.inbox === inbox && g.canMarkRead);
  }
  protected select(inbox: string, checked: boolean): void {
    this.grants.update((grants) =>
      checked
        ? [...grants.filter((g) => g.inbox !== inbox), { inbox, canMarkRead: false }]
        : grants.filter((g) => g.inbox !== inbox),
    );
  }
  protected markRead(inbox: string, checked: boolean): void {
    this.grants.update((grants) =>
      grants.map((g) => (g.inbox === inbox ? { ...g, canMarkRead: checked } : g)),
    );
  }
  protected edit(client: Client): void {
    if (this.disabled() || this.key() || client.revokedAtMillis !== null) return;
    this.editing.set(client.id);
    this.name.set(client.name);
    this.grants.set(client.grants.map((g) => ({ ...g })));
    this.error.set('');
    this.notice.set('');
    document
      .getElementById('access-editor')
      ?.scrollIntoView({ block: 'center', behavior: 'smooth' });
  }
  protected cancelEdit(): void {
    this.editing.set(null);
    this.name.set('');
    this.grants.set([]);
  }
  protected async save(): Promise<void> {
    if (
      this.disabled() ||
      this.key() ||
      (this.editing() === null &&
        (this.creationUnknown() || !this.name().trim() || !this.grants().length))
    )
      return;
    const generation = this.generation;
    const id = this.editing();
    this.creating = id === null;
    this.busy.set(true);
    this.error.set('');
    this.notice.set('');
    try {
      if (id === null) {
        this.creationId ??= crypto.randomUUID();
        const key = await this.write<NewKey>(
          'POST',
          '/admin/consumers',
          {
            name: this.name().trim(),
            grants: this.grants(),
          },
          this.creationId,
        );
        if (generation !== this.generation) return;
        if (!Number.isSafeInteger(key.id) || !/^ainbox_[a-f0-9]{64}$/.test(key.token))
          throw new Error('Invalid creation receipt');
        this.key.set(key);
        this.creationId = undefined;
        this.notice.set('Ключ создан. Сохраните его сейчас: повторно получить секрет нельзя.');
      } else {
        await this.write('PUT', `/admin/consumers/${id}/grants`, { grants: this.grants() });
        if (generation !== this.generation) return;
        this.notice.set('Права сохранены. Потребитель использует тот же ключ.');
      }
      this.cancelEdit();
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) {
        this.hide();
        this.error.set('Нет локального разрешения. Ключ и данные скрыты.');
      } else if (
        id === null &&
        (!(error instanceof HttpErrorResponse) ||
          error.status === 0 ||
          error.status === 409 ||
          error.status >= 500)
      ) {
        this.creationUnknown.set(true);
        this.unknownReviewed.set(false);
        this.error.set(
          'Результат создания неизвестен. Повтор не выполняется: обновите список и отзовите лишний ключ, если секрет не был получен.',
        );
      } else
        this.error.set(
          'Изменение не подтверждено. Проверьте inbox и текущее состояние ключа, затем обновите список.',
        );
    } finally {
      this.creating = false;
      if (generation === this.generation) this.busy.set(false);
    }
    if (generation === this.generation) await this.refresh(true);
  }
  protected acknowledgeUnknown(): void {
    if (!this.unknownReviewed()) return;
    this.creationUnknown.set(false);
    this.creationId = undefined; // Only an explicit user decision admits a new creation after unknown.
    this.unknownReviewed.set(false);
    this.cancelEdit();
    this.error.set('');
  }
  protected async revoke(id: number): Promise<void> {
    if (this.disabled() || this.confirmingRevoke() !== id) return;
    const generation = this.generation;
    this.busy.set(true);
    this.error.set('');
    try {
      await this.write('POST', `/admin/consumers/${id}/revoke`, {});
      if (generation !== this.generation) return;
      if (this.key()?.id === id) this.key.set(null);
      if (this.editing() === id) this.cancelEdit();
      this.notice.set('Доступ отозван. История обращений сохранена.');
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) this.hide();
      this.error.set('Отзыв не подтверждён. Обновите список перед следующим действием.');
    } finally {
      if (generation === this.generation) {
        this.busy.set(false);
        this.confirmingRevoke.set(null);
      }
    }
    if (generation === this.generation) await this.refresh(true);
  }
  protected async lock(): Promise<void> {
    this.hide();
    this.error.set('');
    try {
      await this.write('POST', '/admin/lock', {});
    } catch {
      this.error.set(
        'Данные скрыты. Блокировка на сервере не подтверждена; закройте страницу и проверьте соединение.',
      );
    }
  }
}
