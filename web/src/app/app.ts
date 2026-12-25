import {
  Component,
  DestroyRef,
  ElementRef,
  computed,
  effect,
  inject,
  signal,
  viewChild,
  untracked,
} from '@angular/core';
import { DatePipe, NgTemplateOutlet } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, fromEvent, timer, timeout } from 'rxjs';
import { TelegramChannel, TelegramChannelView } from './telegram-channel';
import { VkSettings, VkSettingsView } from './vk-settings';
import { ConsumerAccess } from './consumer-access';
import { OwnerLogin } from './owner-login';
import { OwnerSession } from './owner-session';

interface QuestionField {
  type: 'text' | 'singleChoice' | 'multipleChoice';
  title: string;
  required: boolean;
  description?: string;
  options?: { label: string; description?: string }[];
  allowCustom?: boolean;
}
interface Entry {
  id: string;
  kind: string;
  status: string;
  source: string;
  title: string;
  message: string;
  sessionId: string | null;
  createdAtMillis: number | null;
  readAtMillis?: number | null;
  sourceId?: number;
  sessionTitle?: string;
  projectId?: string;
  executionId?: string;
  messageId?: string;
  requestId?: string;
  questionFields?: QuestionField[];
}
interface Page {
  items: Entry[];
  nextBefore: string | null;
}
type ChannelAvailability = 'loading' | 'available' | 'unsupported' | 'unavailable';

@Component({
  imports: [DatePipe, NgTemplateOutlet, TelegramChannel, VkSettings, ConsumerAccess, OwnerLogin],
  selector: 'app-root',
  styleUrl: './app.scss',
  templateUrl: './app.html',
})
export class App {
  private readonly http = inject(HttpClient);
  private readonly destroyRef = inject(DestroyRef);
  private readonly owner = inject(OwnerSession);
  private readonly content = viewChild<ElementRef<HTMLElement>>('content');
  private revision = 0;
  private vkRevision = 0;
  private telegramRevision = 0;
  private readRevision = 0;
  protected readonly readBusy = signal<Record<string, boolean>>({});
  protected readonly readErrors = signal<Record<string, string>>({});
  protected readonly authNavigation = signal(0);
  protected readonly notice = signal('');
  protected readonly section = signal<'inbox' | 'connections' | 'consumers'>('inbox');
  protected readonly title = computed(
    () =>
      ({ inbox: 'Входящие', connections: 'Каналы связи', consumers: 'Источники' })[this.section()],
  );
  protected readonly state = signal<'loading' | 'ready' | 'unavailable'>('loading');
  protected readonly checkedAt = signal<Date | null>(null);
  protected readonly locked = signal(true);
  protected readonly accessChecking = signal(false);
  protected readonly setupChannel = signal<'Telegram' | 'VK' | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly entries = signal<Entry[]>([]);
  protected readonly nextBefore = signal<string | null>(null);
  protected readonly history = signal(false);
  protected readonly filter = signal<'all' | 'pending'>('all');
  protected readonly connection = signal<TelegramChannelView | null>(null);
  protected readonly telegramAvailability = signal<ChannelAvailability>('loading');
  protected readonly telegramExpanded = signal(false);
  protected readonly vkConnection = signal<VkSettingsView | null>(null);
  protected readonly vkAvailability = signal<ChannelAvailability>('loading');
  protected readonly vkExpanded = signal(false);
  protected readonly visible = computed(() =>
    this.entries().filter((e) => this.filter() === 'all' || e.status === 'pending'),
  );
  protected readonly pendingCount = computed(
    () => this.entries().filter((e) => e.status === 'pending').length,
  );

  constructor() {
    effect(() => {
      this.owner.generation();
      const confirmed = this.owner.confirmed();
      untracked(() => {
        if (!confirmed) this.accessChanged(true);
        else {
          this.locked.set(false);
          this.notice.set('');
          this.refreshSection();
        }
      });
    });
    this.navigate();
    fromEvent(window, 'hashchange')
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => this.navigate());
    fromEvent(window, 'focus')
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => {
        if (!this.locked()) void this.checkAccess();
      });
    timer(30000, 30000)
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => {
        if (!this.locked()) void this.checkAccess();
      });
    this.refresh();
  }

  private navigate(): void {
    this.revision++;
    this.vkRevision++;
    this.authNavigation.update((value) => value + 1);
    this.busy.set(false);
    this.clearReadRequests();
    const url = new URL(window.location.href);
    if (url.searchParams.get('view') === 'consumers') {
      url.searchParams.delete('view');
      if (!url.hash) url.hash = '#consumers';
      window.history.replaceState(window.history.state, '', url.pathname + url.search + url.hash);
    }
    const hash = window.location.hash;
    this.setupChannel.set(null);
    // Start the selected section at its beginning, not at the previous section's offset.
    this.content()?.nativeElement.scrollTo({ top: 0, left: 0, behavior: 'instant' });
    this.section.set(
      ['#integrations', '#consumers'].includes(hash)
        ? 'consumers'
        : ['#channels', '#connections', '#telegram', '#vk'].includes(hash)
          ? 'connections'
          : 'inbox',
    );
    if (hash === '#telegram') this.telegramExpanded.set(true);
    if (hash === '#vk') this.vkExpanded.set(true);
    if (!this.locked()) this.refreshSection();
  }

  protected refresh(): void {
    if (this.state() === 'loading' && this.checkedAt()) return;
    this.state.set('loading');
    this.http
      .get<{ status?: unknown }>('/health')
      .pipe(timeout(5000), takeUntilDestroyed(this.destroyRef))
      .subscribe({
        next: (result) => {
          this.state.set(result.status === 'ok' ? 'ready' : 'unavailable');
          this.checkedAt.set(new Date());
        },
        error: () => {
          this.state.set('unavailable');
          this.checkedAt.set(new Date());
        },
      });
  }

  private request<T>(path: string): Promise<T> {
    return firstValueFrom(
      this.http.get<T>(path).pipe(timeout(15000), takeUntilDestroyed(this.destroyRef)),
    );
  }

  protected async checkAccess(): Promise<void> {
    if (this.accessChecking()) return;
    this.accessChecking.set(true);
    const revision = this.revision;
    const generation = this.owner.generation();
    try {
      await this.request<void>('/admin/session');
    } catch (error) {
      if (revision !== this.revision || generation !== this.owner.generation()) return;
      this.accessChanged(true);
      this.error.set(
        error instanceof HttpErrorResponse && [401, 403].includes(error.status)
          ? 'Сеанс завершён или отклонён. Войдите с логином и паролем.'
          : 'Не удалось подтвердить сеанс. Личные данные скрыты; проверьте соединение.',
      );
      return;
    } finally {
      this.accessChecking.set(false);
    }
    if (
      revision === this.revision &&
      generation === this.owner.generation() &&
      this.owner.confirm(generation)
    ) {
      const requestedChannel = this.setupChannel();
      this.locked.set(false);
      this.setupChannel.set(null);
      if (requestedChannel === 'Telegram') this.telegramExpanded.set(true);
      if (requestedChannel === 'VK') this.vkExpanded.set(true);
      this.error.set('');
      this.refreshSection();
    }
  }

  private refreshSection(): void {
    if (this.section() === 'inbox') void this.refreshInbox();
    else if (this.section() === 'connections') void this.refreshChannels(this.revision);
  }

  protected consumerAccessLost(): void {
    this.accessChanged(true);
    this.error.set('Сеанс недоступен. Войдите снова; ключи и личные данные скрыты.');
  }

  private async refreshChannels(revision: number): Promise<void> {
    const telegramRevision = ++this.telegramRevision;
    if (this.telegramAvailability() !== 'available') this.telegramAvailability.set('loading');
    void this.refreshVk(revision);
    try {
      const settings = await this.request<TelegramChannelView>('/admin/channels/telegram');
      if (revision === this.revision && telegramRevision === this.telegramRevision) {
        this.connection.set(settings);
        this.telegramAvailability.set('available');
      }
    } catch (error) {
      if (revision !== this.revision || telegramRevision !== this.telegramRevision) return;
      this.connection.set(null);
      this.telegramExpanded.set(false);
      this.telegramAvailability.set(
        error instanceof HttpErrorResponse && error.status === 404 ? 'unsupported' : 'unavailable',
      );
      if (error instanceof HttpErrorResponse && [401, 403].includes(error.status))
        this.accessChanged(true);
    }
  }

  private async refreshVk(revision: number): Promise<void> {
    const vkRevision = ++this.vkRevision;
    if (this.vkAvailability() !== 'available') this.vkAvailability.set('loading');
    try {
      const settings = await this.request<VkSettingsView>('/admin/vk');
      if (revision === this.revision && vkRevision === this.vkRevision) {
        this.vkConnection.set(settings);
        this.vkAvailability.set('available');
      }
    } catch (error) {
      if (revision !== this.revision || vkRevision !== this.vkRevision) return;
      this.vkConnection.set(null);
      this.vkExpanded.set(false);
      this.vkAvailability.set(
        error instanceof HttpErrorResponse && error.status === 404 ? 'unsupported' : 'unavailable',
      );
      if (error instanceof HttpErrorResponse && [401, 403].includes(error.status))
        this.accessChanged(true);
    }
  }

  protected vkChanged(settings: VkSettingsView): void {
    this.vkRevision++;
    this.vkConnection.set(settings);
  }

  protected telegramChanged(view: TelegramChannelView): void {
    this.telegramRevision++;
    this.connection.set(view);
    this.telegramAvailability.set('available');
  }

  protected telegramStatus(): string {
    if (this.locked() || this.telegramAvailability() !== 'available')
      return this.channelStatus(this.telegramAvailability(), false, false);
    const view = this.connection();
    if (view?.connection === 'notConfigured') return 'Адаптер не подготовлен';
    if (view?.connection === 'unavailable') return 'Адаптер недоступен';
    const setup = view?.status?.setup;
    if (setup?.delivery?.enabled)
      return view?.status?.worker?.active
        ? 'Включено · worker работает'
        : 'Включено · worker не работает';
    return setup?.recipient
      ? 'Получатель подтверждён'
      : setup?.bot
        ? 'Нужна привязка'
        : 'Не настроен';
  }

  protected configure(channel: 'Telegram' | 'VK'): void {
    if (this.locked()) {
      this.setupChannel.set(channel);
      return;
    }
    if (
      (channel === 'Telegram' ? this.telegramAvailability() : this.vkAvailability()) !== 'available'
    )
      return;
    if (channel === 'Telegram') this.telegramExpanded.update((expanded) => !expanded);
    else this.vkExpanded.update((expanded) => !expanded);
  }

  protected checkChannels(): void {
    if (!this.locked()) void this.refreshChannels(this.revision);
  }

  protected channelStatus(
    availability: ChannelAvailability,
    configured: boolean,
    recipient: boolean,
  ): string {
    if (this.locked()) return 'Требуется вход';
    if (availability === 'loading') return 'Проверяем настройки…';
    if (availability === 'unsupported') return 'Недоступен в этом экземпляре';
    if (availability === 'unavailable') return 'Не удалось проверить';
    return recipient ? 'Получатель подтверждён' : configured ? 'Нужна привязка' : 'Не настроен';
  }

  protected accessChanged(locked: boolean): void {
    if (locked && this.owner.confirmed()) this.owner.clear();
    this.locked.set(locked);
    this.setupChannel.set(null);
    if (locked) {
      this.clearReadRequests();
      this.telegramAvailability.set('loading');
      this.vkAvailability.set('loading');
      this.telegramExpanded.set(false);
      this.vkExpanded.set(false);
      this.vkConnection.set(null);
      this.vkRevision++;
      this.revision++;
      this.busy.set(false);
      this.entries.set([]);
      this.nextBefore.set(null);
      this.connection.set(null);
      this.error.set('');
    }
  }

  protected async lock(): Promise<void> {
    const token = this.owner.currentToken();
    // Subscribe with the captured old bearer before clearing local state.
    const revoke = token
      ? firstValueFrom(
          this.http
            .post('/admin/auth/logout', {}, { headers: { Authorization: `Bearer ${token}` } })
            .pipe(timeout(15000), takeUntilDestroyed(this.destroyRef)),
        )
      : Promise.reject(new Error('No owner session'));
    this.owner.clear();
    const generation = this.owner.generation();
    this.accessChanged(true);
    this.telegramExpanded.set(false);
    try {
      await revoke;
      if (generation === this.owner.generation())
        this.notice.set('Вы вышли. Сервер подтвердил завершение этого сеанса.');
    } catch {
      if (generation === this.owner.generation())
        this.error.set(
          'Локальный сеанс завершён, данные скрыты. Серверный выход не подтверждён: прежний сеанс может действовать до истечения срока.',
        );
    }
  }

  protected async refreshInbox(append = false): Promise<void> {
    if (this.locked() || this.busy()) return;
    this.clearReadRequests();
    const revision = ++this.revision;
    const cursor = append ? this.nextBefore() : null;
    if (append && !cursor) return;
    this.busy.set(true);
    this.error.set('');
    try {
      const page = await this.request<Page>(
        `/admin/inbox?history=${this.history()}&limit=10${cursor ? `&before=${encodeURIComponent(cursor)}` : ''}`,
      );
      if (revision !== this.revision) return;
      this.locked.set(false);
      this.setupChannel.set(null);
      void this.refreshChannels(revision);
      const old = append ? this.entries() : [];
      this.entries.set([
        ...old,
        ...page.items.filter((e) => !old.some((previous) => previous.id === e.id)),
      ]);
      this.nextBefore.set(page.nextBefore);
    } catch (error) {
      if (revision !== this.revision) return;
      if (error instanceof HttpErrorResponse && [401, 403].includes(error.status))
        this.accessChanged(true);
      else {
        this.entries.set([]);
        this.nextBefore.set(null);
        this.connection.set(null);
        this.error.set(
          'Не удалось обновить обращения. Данные скрыты, чтобы не показывать устаревшее состояние. Повторите запрос.',
        );
      }
    } finally {
      if (revision === this.revision) this.busy.set(false);
    }
  }

  protected async toggleHistory(value: boolean): Promise<void> {
    if (this.busy()) return;
    this.history.set(value);
    await this.refreshInbox();
  }

  private clearReadRequests(): void {
    this.readRevision++;
    this.readBusy.set({});
    this.readErrors.set({});
  }

  protected canMarkRead(entry: Entry): boolean {
    return /^n:[1-9]\d*$/.test(entry.id) && entry.readAtMillis === null;
  }

  protected async markRead(entry: Entry): Promise<void> {
    if (
      this.locked() ||
      this.busy() ||
      this.section() !== 'inbox' ||
      this.readBusy()[entry.id] ||
      !this.entries().includes(entry) ||
      !this.canMarkRead(entry)
    )
      return;
    const revision = this.revision;
    const readRevision = this.readRevision;
    const current = () =>
      revision === this.revision &&
      readRevision === this.readRevision &&
      !this.locked() &&
      this.section() === 'inbox' &&
      this.entries().includes(entry);
    this.readBusy.update((rows) => ({ ...rows, [entry.id]: true }));
    this.readErrors.update((rows) => ({ ...rows, [entry.id]: '' }));
    try {
      const receipt = await firstValueFrom(
        this.http
          .put<{ id: string; readAtMillis: number }>(
            `/admin/inbox/${encodeURIComponent(entry.id)}/read`,
            null,
            { headers: { 'X-AInbox-Admin': '1' } },
          )
          .pipe(timeout(15000), takeUntilDestroyed(this.destroyRef)),
      );
      if (!current()) return;
      if (
        receipt.id !== entry.id ||
        !Number.isSafeInteger(receipt.readAtMillis) ||
        receipt.readAtMillis <= 0
      )
        throw new Error('Invalid read receipt');
      this.entries.update((rows) =>
        rows.map((row) =>
          row === entry
            ? {
                ...row,
                readAtMillis: receipt.readAtMillis,
                status: row.status === 'unread' ? 'read' : row.status,
              }
            : row,
        ),
      );
      if (!this.history()) this.entries.update((rows) => rows.filter((row) => row.id !== entry.id));
    } catch (error) {
      if (!current()) return;
      if (error instanceof HttpErrorResponse && [401, 403].includes(error.status))
        this.accessChanged(true);
      else
        this.readErrors.update((rows) => ({
          ...rows,
          [entry.id]:
            'Не удалось подтвердить отметку прочтения. Результат неизвестен. Обновите список или повторите действие явно.',
        }));
    } finally {
      if (revision === this.revision && readRevision === this.readRevision)
        this.readBusy.update((rows) => ({ ...rows, [entry.id]: false }));
    }
  }

  protected kindLabel(kind: string): string {
    return (
      (
        {
          permission: 'Разрешение',
          form: 'Вопрос агента',
          text: 'Текстовый ответ',
          choice: 'Выбор',
          completion: 'Итог выполнения',
          notification: 'Уведомление',
        } as Record<string, string>
      )[kind] ?? 'Обращение'
    );
  }
  protected statusLabel(status: string): string {
    return (
      (
        {
          pending: 'Нужен ответ',
          answered: 'Ответ сохранён',
          applied: 'Ответ применён',
          rejected: 'Ответ отклонён',
          cancelled: 'Отменено',
          closed: 'Закрыто',
          unread: 'Не прочитано',
          read: 'Прочитано',
        } as Record<string, string>
      )[status] ?? 'Неизвестное состояние'
    );
  }
  protected fieldTypeLabel(kind: QuestionField['type']): string {
    return {
      text: 'Свободный текст',
      singleChoice: 'Один вариант',
      multipleChoice: 'Несколько вариантов',
    }[kind];
  }
}
