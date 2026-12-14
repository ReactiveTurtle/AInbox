import { Component, DestroyRef, inject, output, signal } from '@angular/core';
import { DatePipe } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { firstValueFrom, timeout } from 'rxjs';

interface Recipient {
  userId: number;
  peerId: number;
}
export interface VkSettingsView {
  revision: string | null;
  group: { id: number; name: string } | null;
  recipient: Recipient | null;
  pairing: { id: string; expiresAt: number; candidate: Recipient | null } | null;
}

@Component({
  selector: 'app-vk-settings',
  imports: [DatePipe],
  templateUrl: './vk-settings.html',
  styleUrl: './vk-settings.scss',
})
export class VkSettings {
  readonly accessChanged = output<boolean>();
  readonly settingsChanged = output<VkSettingsView>();
  private readonly http = inject(HttpClient);
  private readonly destroyRef = inject(DestroyRef);
  protected readonly settings = signal<VkSettingsView | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly notice = signal('');
  protected readonly command = signal('');
  protected readonly ownership = signal(false);
  protected readonly uncertainTest = signal(false);

  constructor() {
    void this.refresh();
  }
  private request<T>(method: string, suffix = '', body?: unknown): Promise<T> {
    return firstValueFrom(
      this.http
        .request<T>(method, `/admin/vk${suffix}`, { body, headers: { 'X-AInbox-Admin': '1' } })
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
      this.accessChanged.emit(false);
    } catch (error) {
      if (error instanceof HttpErrorResponse && error.status === 401) {
        this.settings.set(null);
        this.command.set('');
        this.accessChanged.emit(true);
      } else {
        this.error.set(
          error instanceof HttpErrorResponse && typeof error.error?.error === 'string'
            ? error.error.error
            : 'Не удалось выполнить действие VK. Обновите статус и проверьте соединение.',
        );
      }
    } finally {
      this.busy.set(false);
    }
  }
  protected async refresh(): Promise<void> {
    await this.run(async () => {
      this.settings.set(await this.request<VkSettingsView>('GET'));
    });
  }
  protected async save(group: HTMLInputElement, input: HTMLInputElement): Promise<void> {
    if (this.busy()) return;
    const token = input.value;
    input.value = '';
    if (
      !/^\d+$/.test(group.value) ||
      Number(group.value) < 1 ||
      Number(group.value) >= 2_000_000_000
    ) {
      this.error.set('Введите положительный числовой ID сообщества VK без club и знака минус.');
      return;
    }
    await this.run(async () => {
      this.settings.set(
        await this.request<VkSettingsView>('PUT', '', {
          groupId: Number(group.value),
          token,
          expectedRevision: this.settings()?.revision ?? null,
        }),
      );
      this.command.set('');
      this.ownership.set(false);
      this.uncertainTest.set(false);
      this.notice.set(
        'Сообщество проверено. Ключ защищён Windows Credential Manager. Теперь привяжите личного получателя.',
      );
    });
  }
  protected async begin(): Promise<void> {
    await this.run(async () => {
      const result = await this.request<{ settings: VkSettingsView; command: string }>(
        'POST',
        '/pairing',
        { revision: this.settings()?.revision, pollingOwnershipConfirmed: this.ownership() },
      );
      this.settings.set(result.settings);
      this.command.set(result.command);
      this.notice.set('Отправьте команду сообществу в личном диалоге, затем проверьте код.');
    });
  }
  protected async poll(): Promise<void> {
    await this.run(async () => {
      const state = await this.request<VkSettingsView>('POST', '/pairing/check', {
        revision: this.settings()?.revision,
      });
      this.settings.set(state);
      if (state.pairing?.candidate) {
        this.command.set('');
        this.notice.set('Код получен. Сверьте ID и подтвердите получателя отдельной кнопкой.');
      } else
        this.notice.set(
          'Код пока не получен. Проверьте команду и повторите проверку до истечения срока.',
        );
    });
  }
  protected async confirm(): Promise<void> {
    const state = this.settings();
    const candidate = state?.pairing?.candidate;
    if (!candidate) return;
    await this.run(async () => {
      this.settings.set(
        await this.request<VkSettingsView>('POST', '/pairing/confirm', {
          revision: state?.revision,
          pairingId: state?.pairing?.id,
          userId: candidate.userId,
          peerId: candidate.peerId,
        }),
      );
      this.command.set('');
      this.notice.set('Личный получатель подтверждён. Можно отправить тестовое сообщение.');
    });
  }
  protected async test(): Promise<void> {
    if (
      this.uncertainTest() &&
      !window.confirm(
        'Предыдущая отправка могла дойти до VK. Проверьте чат. Отправить ещё одно отдельное тестовое сообщение?',
      )
    )
      return;
    await this.run(async () => {
      this.uncertainTest.set(true);
      await this.request('POST', '/test', { revision: this.settings()?.revision });
      this.uncertainTest.set(false);
      this.notice.set(
        'VK принял тестовое сообщение для подтверждённого диалога. Прочтение не подтверждено.',
      );
    });
  }
  protected async disconnect(): Promise<void> {
    if (
      !window.confirm(
        'Удалить подключение VK из AInbox? Ключ в VK не отзывается. Telegram не изменится.',
      )
    )
      return;
    await this.run(async () => {
      this.settings.set(
        await this.request<VkSettingsView>('POST', '/disconnect', {
          revision: this.settings()?.revision,
        }),
      );
      this.command.set('');
      this.ownership.set(false);
      this.uncertainTest.set(false);
      this.notice.set('Подключение VK удалено из AInbox. Telegram не изменён.');
    });
  }
}
