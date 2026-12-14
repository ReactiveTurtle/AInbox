import { Component, DestroyRef, computed, inject, signal } from '@angular/core';
import { DatePipe } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, fromEvent, timer, timeout } from 'rxjs';
import { TelegramSettings, Settings } from './telegram-settings';
import { VkSettings, VkSettingsView } from './vk-settings';

interface Entry {
  id: string;
  kind: string;
  status: string;
  source: string;
  title: string;
  message: string;
  sessionId: string | null;
  createdAtMillis: number | null;
}
interface Page {
  items: Entry[];
  nextBefore: string | null;
}

@Component({
  imports: [DatePipe, TelegramSettings, VkSettings],
  selector: 'app-root',
  styleUrl: './app.scss',
  templateUrl: './app.html',
})
export class App {
  private readonly http = inject(HttpClient);
  private readonly destroyRef = inject(DestroyRef);
  private revision = 0;
  private vkRevision = 0;
  protected readonly section = signal<'inbox' | 'connections'>('inbox');
  protected readonly state = signal<'loading' | 'ready' | 'unavailable'>('loading');
  protected readonly checkedAt = signal<Date | null>(null);
  protected readonly locked = signal(true);
  protected readonly setupChannel = signal<'Telegram' | 'VK' | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly entries = signal<Entry[]>([]);
  protected readonly nextBefore = signal<string | null>(null);
  protected readonly history = signal(false);
  protected readonly filter = signal<'all' | 'pending'>('all');
  protected readonly connection = signal<Settings | null>(null);
  protected readonly telegramExpanded = signal(false);
  protected readonly vkConnection = signal<VkSettingsView | null>(null);
  protected readonly vkExpanded = signal(false);
  protected readonly visible = computed(() =>
    this.entries().filter((e) => this.filter() === 'all' || e.status === 'pending'),
  );
  protected readonly pendingCount = computed(
    () => this.entries().filter((e) => e.status === 'pending').length,
  );

  constructor() {
    this.navigate();
    fromEvent(window, 'hashchange')
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => this.navigate());
    fromEvent(window, 'focus')
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => {
        if (!this.locked()) void this.refreshInbox();
      });
    timer(30000, 30000)
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe(() => {
        if (!this.locked()) void this.checkAccess();
      });
    this.refresh();
    void this.refreshInbox();
  }

  private navigate(): void {
    const hash = window.location.hash;
    this.section.set(['#connections', '#telegram', '#vk'].includes(hash) ? 'connections' : 'inbox');
    if (hash === '#telegram') this.telegramExpanded.set(true);
    if (hash === '#vk') this.vkExpanded.set(true);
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

  private async checkAccess(): Promise<void> {
    const revision = this.revision;
    try {
      const settings = await this.request<Settings>('/admin/telegram');
      if (revision === this.revision) this.connection.set(settings);
      if (revision === this.revision) void this.refreshVk(revision);
    } catch (error) {
      if (revision !== this.revision) return;
      if (error instanceof HttpErrorResponse && error.status === 401) this.accessChanged(true);
      else this.connection.set(null);
    }
  }

  private async refreshVk(revision: number): Promise<void> {
    const vkRevision = ++this.vkRevision;
    try {
      const settings = await this.request<VkSettingsView>('/admin/vk');
      if (revision === this.revision && vkRevision === this.vkRevision)
        this.vkConnection.set(settings);
    } catch (error) {
      if (revision !== this.revision || vkRevision !== this.vkRevision) return;
      this.vkConnection.set(null);
      if (error instanceof HttpErrorResponse && error.status === 401) this.accessChanged(true);
    }
  }

  protected vkChanged(settings: VkSettingsView): void {
    this.vkRevision++;
    this.vkConnection.set(settings);
  }

  protected configure(channel: 'Telegram' | 'VK'): void {
    if (this.locked()) {
      this.setupChannel.set(channel);
      document.getElementById('access-help')?.setAttribute('open', '');
      document.getElementById('access-heading')?.focus();
      return;
    }
    if (channel === 'Telegram') this.telegramExpanded.update((expanded) => !expanded);
    else this.vkExpanded.update((expanded) => !expanded);
  }

  protected accessChanged(locked: boolean): void {
    this.locked.set(locked);
    this.setupChannel.set(null);
    if (locked) {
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
    this.accessChanged(true);
    this.telegramExpanded.set(false);
    try {
      await firstValueFrom(
        this.http
          .post('/admin/lock', {}, { headers: { 'X-AInbox-Admin': '1' } })
          .pipe(timeout(15000), takeUntilDestroyed(this.destroyRef)),
      );
      this.accessChanged(true);
      this.telegramExpanded.set(false);
    } catch {
      this.accessChanged(true);
      this.error.set(
        'Локальные данные скрыты. Не удалось подтвердить блокировку на сервере; обновите страницу.',
      );
    }
  }

  protected async refreshInbox(append = false): Promise<void> {
    if (this.busy()) return;
    const revision = ++this.revision;
    const cursor = append ? this.nextBefore() : null;
    if (append && !cursor) return;
    this.busy.set(true);
    this.error.set('');
    try {
      const settings = await this.request<Settings>('/admin/telegram');
      const page = await this.request<Page>(
        `/admin/inbox?history=${this.history()}&limit=10${cursor ? `&before=${encodeURIComponent(cursor)}` : ''}`,
      );
      if (revision !== this.revision) return;
      this.connection.set(settings);
      this.locked.set(false);
      this.setupChannel.set(null);
      void this.refreshVk(revision);
      const old = append ? this.entries() : [];
      this.entries.set([
        ...old,
        ...page.items.filter((e) => !old.some((previous) => previous.id === e.id)),
      ]);
      this.nextBefore.set(page.nextBefore);
    } catch (error) {
      if (revision !== this.revision) return;
      if (error instanceof HttpErrorResponse && error.status === 401) this.accessChanged(true);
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
}
