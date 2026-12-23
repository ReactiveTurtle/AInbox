import { Component, DestroyRef, inject, input, output, signal } from '@angular/core';
import { DatePipe } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, timeout } from 'rxjs';

interface Recipient {
  userId: number;
  chatId: number;
  name: string;
}
export interface Settings {
  revision: string | null;
  bot: { id: number; username: string; name: string } | null;
  recipient: Recipient | null;
  pairing: { id: string; expiresAt: number; candidate: Recipient | null } | null;
  deliveryEnabled: boolean;
  unknown: number;
  watch: { origin: string; sessions: string[] } | null;
}

@Component({
  selector: 'app-telegram-settings',
  imports: [DatePipe],
  templateUrl: './telegram-settings.html',
  styleUrl: './telegram-settings.scss',
})
export class TelegramSettings {
  readonly adapterOnly = input(false);
  readonly accessChanged = output<boolean>();
  readonly settingsChanged = output<Settings>();
  private readonly http = inject(HttpClient);
  private readonly destroyRef = inject(DestroyRef);
  protected readonly settings = signal<Settings | null>(null);
  protected readonly locked = signal(true);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly notice = signal('');
  protected readonly command = signal('');
  protected readonly ownership = signal(false);
  protected readonly choices = signal<{ id: string; title: string; managed: boolean }[]>([]);
  protected readonly selected = signal<string[]>([]);
  protected readonly all = signal(false);
  protected toggle(id: string, yes: boolean) {
    this.selected.set(yes ? [...this.selected(), id] : this.selected().filter((x) => x !== id));
  }
  protected async load() {
    await this.run(async () => {
      this.choices.set((await this.request<{ items: any[] }>('GET', 'telegram/sessions')).items);
      this.selected.set(this.settings()?.watch?.sessions ?? []);
    });
  }
  protected async enable() {
    await this.run(async () => {
      this.settings.set(
        await this.request<Settings>('POST', 'telegram/watch', {
          sessions: this.selected(),
          all: this.all(),
          enabled: true,
        }),
      );
      this.notice.set('Доставка включена. Старые итоги не отправляются.');
    });
  }
  protected async pause() {
    await this.run(async () => {
      this.settings.set(
        await this.request<Settings>('POST', 'telegram/watch', { sessions: [], enabled: false }),
      );
    });
  }

  constructor() {
    void this.refresh();
  }

  private request<T>(method: string, path: string, body?: unknown): Promise<T> {
    return firstValueFrom(
      this.http
        .request<T>(method, `/admin/${path}`, {
          body,
          headers: { 'X-AInbox-Admin': '1' },
        })
        .pipe(timeout(25000), takeUntilDestroyed(this.destroyRef)),
    );
  }

  private async run(action: () => Promise<void>): Promise<void> {
    if (this.busy()) return;
    this.busy.set(true);
    this.error.set('');
    this.notice.set('');
    try {
      await action();
      if (this.settings()) this.settingsChanged.emit(this.settings()!);
      this.accessChanged.emit(this.locked());
    } catch (error) {
      if (error instanceof HttpErrorResponse && error.status === 401) {
        this.locked.set(true);
        this.settings.set(null);
        this.command.set('');
        this.accessChanged.emit(true);
      } else {
        this.error.set(
          error instanceof HttpErrorResponse && typeof error.error?.error === 'string'
            ? error.error.error
            : 'Не удалось выполнить действие. Проверьте соединение и обновите статус.',
        );
      }
    } finally {
      this.busy.set(false);
    }
  }

  protected async refresh(): Promise<void> {
    await this.run(async () => {
      this.settings.set(await this.request<Settings>('GET', 'telegram'));
      this.locked.set(false);
    });
  }

  protected async save(input: HTMLInputElement): Promise<void> {
    const token = input.value;
    input.value = '';
    if (!token || this.busy()) return;
    await this.run(async () => {
      const saved = await this.request<Settings>('PUT', 'telegram', {
        token,
        expectedRevision: this.settings()?.revision ?? null,
      });
      this.settings.set(saved);
      this.command.set('');
      this.ownership.set(false);
      this.notice.set(
        'Бот проверен, токен сохранён в Windows Credential Manager. Теперь привяжите получателя.',
      );
    });
  }

  protected async checkBot(): Promise<void> {
    await this.run(async () => {
      this.settings.set(
        await this.request<Settings>('POST', 'telegram/check', {
          revision: this.settings()?.revision,
        }),
      );
      this.notice.set(
        'Бот доступен, webhook не настроен. Это не проверка отсутствия другого polling-потребителя.',
      );
    });
  }

  protected async begin(): Promise<void> {
    await this.run(async () => {
      const response = await this.request<{ settings: Settings; command: string }>(
        'POST',
        'telegram/pairing',
        {
          revision: this.settings()?.revision,
          pollingOwnershipConfirmed: this.ownership(),
        },
      );
      this.settings.set(response.settings);
      this.command.set(response.command);
      this.notice.set(
        'Отправьте команду ниже боту в личном чате, затем нажмите «Проверить код в Telegram».',
      );
    });
  }

  protected async poll(): Promise<void> {
    await this.run(async () => {
      const settings = await this.request<Settings>('POST', 'telegram/pairing/check', {
        revision: this.settings()?.revision,
      });
      this.settings.set(settings);
      if (settings.pairing?.candidate) {
        this.command.set('');
        this.notice.set(
          'Код получен. Проверьте пользователя и chat ID, затем подтвердите получателя.',
        );
      } else {
        this.notice.set(
          'Код пока не получен. Проверьте команду и повторите проверку до истечения срока.',
        );
      }
    });
  }

  protected async confirm(): Promise<void> {
    const settings = this.settings();
    const candidate = settings?.pairing?.candidate;
    if (!candidate) return;
    await this.run(async () => {
      this.settings.set(
        await this.request<Settings>('POST', 'telegram/pairing/confirm', {
          revision: settings?.revision,
          pairingId: settings?.pairing?.id,
          userId: candidate.userId,
          chatId: candidate.chatId,
        }),
      );
      this.command.set('');
      this.notice.set('Получатель подтверждён. Можно отправить тестовое сообщение.');
    });
  }

  protected async test(): Promise<void> {
    await this.run(async () => {
      await this.request('POST', 'telegram/test', { revision: this.settings()?.revision });
      this.notice.set(
        'Telegram принял тестовое сообщение для подтверждённого чата. Это не подтверждение прочтения.',
      );
    });
  }

  protected async disconnect(): Promise<void> {
    if (!window.confirm('Удалить подключение Telegram из AInbox? Токен в BotFather не отзывается.'))
      return;
    await this.run(async () => {
      this.settings.set(
        await this.request<Settings>('POST', 'telegram/disconnect', {
          revision: this.settings()?.revision,
        }),
      );
      this.command.set('');
      this.ownership.set(false);
      this.notice.set('Подключение удалено из AInbox.');
    });
  }

  protected async lock(): Promise<void> {
    await this.run(async () => {
      await this.request('POST', 'lock');
      this.locked.set(true);
      this.settings.set(null);
      this.command.set('');
    });
  }
}
