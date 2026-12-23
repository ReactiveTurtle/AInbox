import {
  Component,
  DestroyRef,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
  untracked,
} from '@angular/core';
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
interface IntegrationPolicy {
  id: number;
  name: string;
  includeChildSessions: boolean;
  revision: number;
}
interface CompletionPolicy {
  enabled: boolean;
  revision: number;
  enabledSinceMillis: number | null;
}
interface ProducerRegistration {
  id: number;
  name: string;
  createdAtMillis: number;
  revokedAtMillis: number | null;
  canReadOwn: boolean;
  canPublish: boolean;
}

@Component({
  selector: 'app-consumer-access',
  imports: [DatePipe],
  templateUrl: './consumer-access.html',
  styleUrl: './consumer-access.scss',
})
export class ConsumerAccess {
  readonly active = input.required<boolean>();
  readonly accessLost = output<void>();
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
  protected readonly policies = signal<IntegrationPolicy[]>([]);
  protected readonly producers = signal<ProducerRegistration[]>([]);
  protected readonly producerLoading = signal(false);
  protected readonly producerAvailable = signal(false);
  protected readonly producerError = signal('');
  protected readonly producerNotice = signal('');
  protected readonly confirmingProducerRevoke = signal<number | null>(null);
  protected readonly policyLoading = signal(false);
  protected readonly policyAvailable = signal(false);
  protected readonly policyBusy = signal<number | null>(null);
  protected readonly policyError = signal('');
  protected readonly policyNotice = signal('');
  protected readonly completionPolicy = signal<CompletionPolicy | null>(null);
  protected readonly choices = computed(() => {
    const catalog = this.inboxes();
    return [
      ...catalog,
      ...this.grants()
        .filter((g) => !catalog.some((i) => i.inbox === g.inbox))
        .map((g) => ({ inbox: g.inbox, sources: [] })),
    ];
  });
  protected readonly disabled = computed(
    () => this.loading() || this.busy() || this.policyBusy() !== null || !this.available(),
  );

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
    effect(() => {
      const active = this.active();
      untracked(() => {
        if (active) void this.refresh();
        else this.hide();
      });
    });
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
  private hide(notify = false): void {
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
    this.policies.set([]);
    this.completionPolicy.set(null);
    this.producers.set([]);
    this.producerLoading.set(false);
    this.producerAvailable.set(false);
    this.producerError.set('');
    this.producerNotice.set('');
    this.confirmingProducerRevoke.set(null);
    this.policyAvailable.set(false);
    this.policyLoading.set(false);
    this.policyBusy.set(null);
    this.policyError.set('');
    this.policyNotice.set('');
    if (notify) this.accessLost.emit();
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
      this.hide(true);
      this.error.set(
        this.denied(error)
          ? 'Сеанс истёк или завершён. Войдите снова; данные и ключ скрыты.'
          : 'Не удалось подтвердить сеанс. Данные и ключ скрыты; проверьте соединение.',
      );
    }
  }
  protected async refresh(preserveError = false): Promise<void> {
    // Do not invalidate an admitted policy write or strand its pending state.
    if (this.loading() || this.busy() || this.policyBusy() !== null) return;
    const generation = ++this.generation;
    let sessionVerified = false;
    this.loading.set(true);
    this.producers.set([]);
    this.producerAvailable.set(false);
    this.producerLoading.set(true);
    this.producerError.set('');
    this.policyAvailable.set(false);
    this.policies.set([]);
    this.policyLoading.set(true);
    this.policyError.set('');
    if (!preserveError) this.error.set('');
    this.available.set(false);
    try {
      await this.get('/admin/session');
      if (generation !== this.generation) return;
      sessionVerified = true;
      this.locked.set(false);
      void this.loadPolicies(generation);
      void this.loadProducers(generation);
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
      if (this.denied(error) || !sessionVerified) this.hide(true);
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
  private policyRow(value: unknown): IntegrationPolicy {
    if (typeof value !== 'object' || value === null || Array.isArray(value))
      throw new Error('Invalid integration policy');
    const row = value as Record<string, unknown>;
    if (
      Object.keys(row).sort().join(',') !== 'id,includeChildSessions,name,revision' ||
      !Number.isSafeInteger(row['id']) ||
      (row['id'] as number) <= 0 ||
      typeof row['name'] !== 'string' ||
      !row['name'].trim() ||
      typeof row['includeChildSessions'] !== 'boolean' ||
      !Number.isSafeInteger(row['revision']) ||
      (row['revision'] as number) < 0
    )
      throw new Error('Invalid integration policy');
    return {
      id: row['id'] as number,
      name: row['name'],
      includeChildSessions: row['includeChildSessions'],
      revision: row['revision'] as number,
    };
  }
  private producerRow(value: unknown): ProducerRegistration {
    if (typeof value !== 'object' || value === null || Array.isArray(value))
      throw new Error('Invalid Producer registration');
    const row = value as Record<string, unknown>;
    if (
      Object.keys(row).sort().join(',') !==
        'canPublish,canReadOwn,createdAtMillis,id,name,revokedAtMillis' ||
      !Number.isSafeInteger(row['id']) ||
      (row['id'] as number) <= 0 ||
      typeof row['name'] !== 'string' ||
      !row['name'].trim() ||
      !Number.isSafeInteger(row['createdAtMillis']) ||
      (row['createdAtMillis'] as number) <= 0 ||
      !(
        row['revokedAtMillis'] === null ||
        (Number.isSafeInteger(row['revokedAtMillis']) && (row['revokedAtMillis'] as number) > 0)
      ) ||
      typeof row['canReadOwn'] !== 'boolean' ||
      typeof row['canPublish'] !== 'boolean'
    )
      throw new Error('Invalid Producer registration');
    return row as unknown as ProducerRegistration;
  }
  private async loadProducers(generation: number): Promise<void> {
    this.producerLoading.set(true);
    this.producerAvailable.set(false);
    this.producers.set([]);
    this.producerError.set('');
    try {
      const value = await this.get<unknown>('/admin/producers');
      if (generation !== this.generation) return;
      if (!Array.isArray(value)) throw new Error('Invalid Producer list');
      const rows = value.map((row: unknown) => this.producerRow(row));
      if (new Set(rows.map((row) => row.id)).size !== rows.length)
        throw new Error('Duplicate Producer ID');
      this.producers.set(rows);
      this.producerAvailable.set(true);
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) {
        this.hide(true);
        this.error.set('Нет локального разрешения. Ключи и регистрации скрыты.');
      } else
        this.producerError.set(
          error instanceof HttpErrorResponse && error.status === 404
            ? 'У этого экземпляра нет API реестра Producer. Обновите core; старый API не используется как замена.'
            : 'Не удалось проверить регистрации Producer. Это не пустой список и не признак отзыва; обновите список.',
        );
    } finally {
      if (generation === this.generation) this.producerLoading.set(false);
    }
  }
  protected async revokeProducer(row: ProducerRegistration): Promise<void> {
    if (
      this.locked() ||
      this.loading() ||
      this.busy() ||
      this.policyBusy() !== null ||
      !this.producerAvailable() ||
      !this.producers().includes(row) ||
      row.revokedAtMillis !== null ||
      this.confirmingProducerRevoke() !== row.id
    )
      return;
    const generation = this.generation;
    this.busy.set(true);
    this.producerError.set('');
    this.producerNotice.set('');
    try {
      const response = await firstValueFrom(
        this.http
          .post<void>(
            `/admin/producers/${row.id}/revoke`,
            {},
            {
              headers: { 'X-AInbox-Admin': '1' },
              observe: 'response',
            },
          )
          .pipe(timeout(15000), takeUntilDestroyed(this.destroy)),
      );
      if (generation !== this.generation) return;
      if (response.status !== 204) throw new Error('Invalid Producer revoke receipt');
      this.producerNotice.set('Producer-токен отозван. Consumer-регистрации и история сохранены.');
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) {
        this.hide(true);
        this.error.set('Нет локального разрешения. Регистрации скрыты.');
        return;
      }
      this.producerNotice.set(
        'Отзыв Producer не подтверждён: возможна потеря ответа. Повторной отправки нет; проверяем список.',
      );
    } finally {
      if (generation === this.generation) {
        this.busy.set(false);
        this.confirmingProducerRevoke.set(null);
      }
    }
    if (generation === this.generation) {
      await this.loadProducers(generation);
      await this.loadPolicies(generation);
    }
  }
  private async loadPolicies(generation: number): Promise<void> {
    this.policyLoading.set(true);
    this.policyAvailable.set(false);
    this.policies.set([]);
    this.completionPolicy.set(null);
    this.policyError.set('');
    try {
      const [value, completion] = await Promise.all([
        this.get<unknown>('/admin/integrations'),
        this.get<unknown>('/admin/completion-policy'),
      ]);
      if (generation !== this.generation) return;
      if (!Array.isArray(value)) throw new Error('Invalid integration list');
      const rows = value.map((row: unknown) => this.policyRow(row));
      if (new Set(rows.map((row) => row.id)).size !== rows.length)
        throw new Error('Duplicate integration ID');
      this.policies.set(rows);
      this.completionPolicy.set(this.completionRow(completion));
      this.policyAvailable.set(true);
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) {
        this.hide(true);
        this.error.set('Нет локального разрешения. Ключ и данные скрыты.');
      } else
        this.policyError.set(
          error instanceof HttpErrorResponse && error.status === 404
            ? 'Настройки подключений недоступны в этом экземпляре. Старый API не используется как замена; управление ключами доступно отдельно.'
            : 'Не удалось проверить настройки подключений. Это не выключенная настройка и не пустой список. Обновите настройки.',
        );
    } finally {
      if (generation === this.generation) this.policyLoading.set(false);
    }
  }
  private completionRow(value: unknown): CompletionPolicy {
    const row = value as CompletionPolicy;
    if (
      !row ||
      typeof row.enabled !== 'boolean' ||
      !Number.isSafeInteger(row.revision) ||
      row.revision < 0 ||
      !(row.enabled
        ? Number.isSafeInteger(row.enabledSinceMillis) && row.enabledSinceMillis! >= 0
        : row.enabledSinceMillis === null)
    )
      throw new Error('Invalid completion policy');
    return row;
  }
  protected async setCompletionPolicy(input: HTMLInputElement): Promise<void> {
    const row = this.completionPolicy();
    const target = input.checked;
    input.checked = row?.enabled ?? false;
    if (
      !row ||
      this.locked() ||
      this.loading() ||
      this.busy() ||
      this.policyLoading() ||
      this.policyBusy() !== null ||
      target === row.enabled ||
      row.revision === Number.MAX_SAFE_INTEGER
    )
      return;
    const generation = this.generation;
    this.policyBusy.set(0);
    this.policyError.set('');
    this.policyNotice.set('');
    try {
      const saved = this.completionRow(
        await this.write<unknown>('PUT', '/admin/completion-policy', {
          enabled: target,
          expectedRevision: row.revision,
        }),
      );
      if (generation !== this.generation) return;
      if (saved.enabled !== target || saved.revision !== row.revision + 1)
        throw new Error('Invalid completion receipt');
      this.completionPolicy.set(saved);
      this.policyNotice.set('Общая настройка сохранена. Явный выбор сессии важнее неё.');
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) this.hide(true);
      else {
        this.policyNotice.set(
          'Изменение не подтверждено; повторной отправки нет. Проверяем состояние.',
        );
        await this.loadPolicies(generation);
      }
    } finally {
      if (generation === this.generation) this.policyBusy.set(null);
    }
  }
  protected async refreshPolicies(): Promise<void> {
    if (
      this.locked() ||
      this.loading() ||
      this.busy() ||
      this.policyLoading() ||
      this.policyBusy() !== null
    )
      return;
    this.policyNotice.set('');
    await this.loadPolicies(this.generation);
  }
  protected async setPolicy(row: IntegrationPolicy, input: HTMLInputElement): Promise<void> {
    const target = input.checked;
    // The browser toggles the DOM before change; committed state changes only after a valid ACK.
    input.checked = row.includeChildSessions;
    if (
      this.locked() ||
      this.loading() ||
      this.busy() ||
      this.policyLoading() ||
      this.policyBusy() !== null ||
      !this.policyAvailable() ||
      !this.policies().includes(row) ||
      target === row.includeChildSessions ||
      row.revision === Number.MAX_SAFE_INTEGER
    )
      return;
    const generation = this.generation;
    this.policyBusy.set(row.id);
    this.policyError.set('');
    this.policyNotice.set('');
    try {
      const value = await this.write<unknown>(
        'PUT',
        `/admin/integrations/${row.id}/notification-policy`,
        { includeChildSessions: target, expectedRevision: row.revision },
      );
      if (generation !== this.generation) return;
      const saved = this.policyRow(value);
      if (
        saved.id !== row.id ||
        saved.includeChildSessions !== target ||
        saved.revision !== row.revision + 1
      )
        throw new Error('Invalid policy receipt');
      this.policies.update((rows) => rows.map((item) => (item.id === saved.id ? saved : item)));
      this.policyNotice.set('Настройка сохранена. История не изменена.');
    } catch (error) {
      if (generation !== this.generation) return;
      if (this.denied(error)) {
        this.hide(true);
        this.error.set('Нет локального разрешения. Ключ и данные скрыты.');
      } else {
        this.policyNotice.set(
          'Изменение не подтверждено: возможен конфликт или потеря ответа. Повторной отправки нет; проверяем текущее состояние источников.',
        );
        // Includes stale revision, revoked source, invalid ACK and unknown transport outcome.
        await this.loadPolicies(generation);
      }
    } finally {
      if (generation === this.generation) this.policyBusy.set(null);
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
        this.hide(true);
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
      if (this.denied(error)) this.hide(true);
      this.error.set('Отзыв не подтверждён. Обновите список перед следующим действием.');
    } finally {
      if (generation === this.generation) {
        this.busy.set(false);
        this.confirmingRevoke.set(null);
      }
    }
    if (generation === this.generation) await this.refresh(true);
  }
}
