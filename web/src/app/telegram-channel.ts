import { Component, DestroyRef, computed, effect, inject, output, signal } from '@angular/core';
import { DatePipe } from '@angular/common';
import { HttpClient, HttpErrorResponse } from '@angular/common/http';
import { firstValueFrom, timeout } from 'rxjs';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { OwnerSession } from './owner-session';

export interface TelegramRecipient {
  userId: number;
  chatId: number;
  name: string;
}
export interface TelegramTest {
  requestId: string;
  outcome: 'sending' | 'sent' | 'unknown' | 'rejected' | 'rateLimited';
  messageId: number | null;
  retryAtMillis: number | null;
}
export interface TelegramSetup {
  coreOrigin: string;
  consumerId: number | null;
  registration: 'notRegistered' | 'registrationUnconfirmed' | 'registered';
  bot: { id: number; username: string; name: string } | null;
  recipient: TelegramRecipient | null;
  pairingId: string | null;
  pairingExpiresAt: number | null;
  candidate: TelegramRecipient | null;
  delivery: {
    enabled: boolean;
    pending: number;
    sent: number;
    unknown: number;
    sending: number;
    lastTest: TelegramTest | null;
    repliesEnabled?: boolean;
  } | null;
}
export interface TelegramChannelView {
  connection: 'notConfigured' | 'unavailable' | 'available';
  status: {
    protocolVersion: number;
    instanceId: string;
    setup: TelegramSetup;
    worker: { active: boolean; lastError: unknown } | null;
  } | null;
}
interface Inbox {
  inbox: string;
}
interface Consumer {
  id: number;
  revokedAtMillis: number | null;
  grants: {
    inbox: string;
    canMarkRead: boolean;
    canCreateTask?: boolean;
    canAnswerQuestions?: boolean;
  }[];
}

@Component({
  selector: 'app-telegram-channel',
  imports: [DatePipe],
  templateUrl: './telegram-channel.html',
  styleUrl: './telegram-channel.scss',
})
export class TelegramChannel {
  private readonly http = inject(HttpClient);
  private readonly destroy = inject(DestroyRef);
  private readonly owner = inject(OwnerSession);
  readonly changed = output<TelegramChannelView>();
  readonly accessChanged = output<boolean>();
  protected readonly view = signal<TelegramChannelView | null>(null);
  protected readonly setup = computed(() => this.view()?.status?.setup ?? null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly notice = signal('');
  protected readonly ownership = signal(false);
  protected readonly replyConsent = signal(false);
  protected readonly questionConsent = signal(false);
  protected readonly command = signal('');
  protected readonly inboxes = signal<Inbox[]>([]);
  private readonly grants = signal<Consumer['grants']>([]);
  protected readonly accessConfirmed = signal(false);
  protected readonly grantsReady = signal(false);
  protected readonly questionGrants = computed(() => {
    const current = new Set(this.inboxes().map((item) => item.inbox));
    return this.grants().filter((grant) => current.has(grant.inbox));
  });
  protected readonly questionAccessNeeded = computed(() =>
    this.questionGrants().some((grant) => !grant.canAnswerQuestions),
  );
  protected readonly questionAccessPresent = computed(() =>
    this.questionGrants().some((grant) => !!grant.canAnswerQuestions),
  );
  protected readonly questionAllowedCount = computed(
    () => this.questionGrants().filter((grant) => !!grant.canAnswerQuestions).length,
  );
  protected readonly accessNeeded = computed(() =>
    this.inboxes().some((inbox) => !this.grants().some((grant) => grant.inbox === inbox.inbox)),
  );
  protected readonly newTestConfirmed = signal(false);
  protected readonly pendingTest = signal('');
  protected readonly testUncertain = computed(
    () =>
      !!this.pendingTest() ||
      ['sending', 'unknown'].includes(this.setup()?.delivery?.lastTest?.outcome ?? ''),
  );
  private grantSnapshot = '';
  private sequence = 0;
  private destroyed = false;

  constructor() {
    this.destroy.onDestroy(() => {
      this.destroyed = true;
      this.sequence++;
    });
    effect(() => {
      this.owner.generation();
      if (!this.owner.confirmed()) {
        this.sequence++;
        this.view.set(null);
        this.command.set('');
        this.pendingTest.set('');
        this.inboxes.set([]);
        this.grants.set([]);
        this.accessConfirmed.set(false);
        this.grantSnapshot = '';
        this.ownership.set(false);
        this.replyConsent.set(false);
        this.questionConsent.set(false);
        this.busy.set(false);
        this.grantsReady.set(false);
      }
    });
    void this.refresh();
  }

  private current(sequence: number, generation: number): boolean {
    return (
      !this.destroyed &&
      sequence === this.sequence &&
      generation === this.owner.generation() &&
      this.owner.confirmed()
    );
  }
  private request<T>(method: 'GET' | 'POST' | 'PUT', path: string, body?: unknown): Promise<T> {
    return firstValueFrom(
      this.http
        .request<T>(method, path, {
          body,
          headers: method === 'GET' ? {} : { 'X-AInbox-Admin': '1' },
        })
        .pipe(timeout(method === 'GET' ? 10000 : 100000), takeUntilDestroyed(this.destroy)),
    );
  }
  private action<T>(method: 'POST' | 'PUT', path: string, body: unknown): Promise<T> {
    return this.request<T>(method, `/admin/channels/telegram/${path}`, body);
  }
  private explain(error: unknown): void {
    if (error instanceof HttpErrorResponse && [401, 403].includes(error.status)) {
      this.accessChanged.emit(true);
      return;
    }
    const raw = error instanceof HttpErrorResponse ? error.error?.error : null;
    const messages: Record<string, string> = {
      configuration: 'Проверьте введённые данные.',
      unauthorized: 'Бот или Consumer отклонил свои данные доступа. Сеанс владельца не изменён.',
      forbidden: 'Нет прав чтения обращений. Обновите статус и разрешите доступ перед включением.',
      alreadyRunning:
        'Предыдущее действие ещё завершается. Обновите статус, не повторяйте отправку автоматически.',
      pollingConflict:
        'У бота включён webhook или другой polling-потребитель. AInbox не перехватывает подключение.',
      pairingExpired: 'Код устарел или был заменён. Получите новый код.',
      conflict:
        'Действие не соответствует текущей настройке. Обновите статус; существующая привязка не заменяется автоматически.',
      registrationUnknown:
        'Результат регистрации неизвестен. Повторная регистрация автоматически не выполняется.',
      credentialMissing: 'В защищённом хранилище отсутствует ключ адаптера.',
      setupIncomplete:
        'Сначала подключите бота, зарегистрируйте Consumer и подтвердите получателя.',
    };
    this.error.set(
      typeof raw === 'string' && messages[raw]
        ? messages[raw]
        : raw && typeof raw === 'object' && 'rateLimited' in raw
          ? 'Telegram просит подождать. Автоматическая повторная отправка теста не выполняется.'
          : 'Не удалось подтвердить результат действия. Обновите статус перед повтором; начатая операция могла завершиться.',
    );
  }
  private async load(sequence: number, generation: number): Promise<void> {
    this.grantsReady.set(false);
    const view = await this.request<TelegramChannelView>('GET', '/admin/channels/telegram');
    if (!this.current(sequence, generation)) return;
    this.view.set(view);
    this.changed.emit(view);
    const id = view.status?.setup.consumerId ?? null;
    if (view.connection !== 'available' || id === null) {
      this.inboxes.set([]);
      this.grants.set([]);
      this.accessConfirmed.set(false);
      this.grantSnapshot = '';
      return;
    }
    const [inboxes, consumers] = await Promise.all([
      this.request<Inbox[]>('GET', '/admin/consumer-inboxes'),
      this.request<Consumer[]>('GET', '/admin/consumers'),
    ]);
    if (!this.current(sequence, generation)) return;
    const consumer = consumers.find((item) => item.id === id && item.revokedAtMillis === null);
    if (!consumer) {
      this.grantsReady.set(false);
      this.error.set('Регистрация Consumer отозвана или недоступна.');
      return;
    }
    const snapshot = JSON.stringify([
      id,
      inboxes.map((item) => item.inbox).sort(),
      consumer.grants
        .map((grant) => [
          grant.inbox,
          grant.canMarkRead,
          !!grant.canCreateTask,
          !!grant.canAnswerQuestions,
        ])
        .sort(),
    ]);
    if (snapshot !== this.grantSnapshot) {
      this.accessConfirmed.set(false);
      this.replyConsent.set(false);
      this.questionConsent.set(false);
    }
    this.inboxes.set(inboxes);
    this.grants.set(consumer.grants);
    this.grantSnapshot = snapshot;
    this.grantsReady.set(true);
  }
  private async run(
    operation: (sequence: number, generation: number) => Promise<void>,
  ): Promise<void> {
    if (this.busy() || !this.owner.confirmed()) return;
    const sequence = ++this.sequence;
    const generation = this.owner.generation();
    this.busy.set(true);
    this.error.set('');
    this.notice.set('');
    try {
      await operation(sequence, generation);
    } catch (error) {
      if (this.current(sequence, generation)) this.explain(error);
    } finally {
      if (this.current(sequence, generation)) this.busy.set(false);
    }
  }
  protected refresh(): Promise<void> {
    return this.run((sequence, generation) => this.load(sequence, generation));
  }
  protected connect(input: HTMLInputElement): Promise<void> {
    const token = input.value.trim();
    input.value = '';
    return this.run(async (sequence, generation) => {
      await this.action('PUT', 'bot', { token });
      if (!this.current(sequence, generation)) return;
      await this.action('POST', 'register', {});
      if (!this.current(sequence, generation)) return;
      await this.load(sequence, generation);
      if (this.current(sequence, generation))
        this.notice.set('Бот подключён. Подтвердите личный чат через одноразовую команду.');
    });
  }
  protected begin(): Promise<void> {
    return this.run(async (sequence, generation) => {
      const challenge = await this.action<{ command: string }>('POST', 'pairing', {
        pollingOwnershipConfirmed: this.ownership(),
      });
      if (!this.current(sequence, generation)) return;
      this.command.set(challenge.command);
      await this.load(sequence, generation);
    });
  }
  protected register(): Promise<void> {
    return this.run(async (sequence, generation) => {
      await this.action('POST', 'register', {});
      if (this.current(sequence, generation)) await this.load(sequence, generation);
    });
  }
  protected check(): Promise<void> {
    return this.run(async (sequence, generation) => {
      await this.action('POST', 'pairing/check', { pairingId: this.setup()?.pairingId });
      if (this.current(sequence, generation)) await this.load(sequence, generation);
    });
  }
  protected confirm(): Promise<void> {
    const setup = this.setup();
    const candidate = setup?.candidate;
    if (!setup || !candidate) return Promise.resolve();
    return this.run(async (sequence, generation) => {
      await this.action('POST', 'pairing/confirm', {
        pairingId: setup.pairingId,
        userId: candidate.userId,
        chatId: candidate.chatId,
      });
      if (!this.current(sequence, generation)) return;
      this.command.set('');
      await this.load(sequence, generation);
    });
  }
  protected enable(): Promise<void> {
    const setup = this.setup();
    const inboxes = this.inboxes().map((item) => item.inbox);
    const needsAccess = this.accessNeeded();
    if (
      !setup?.consumerId ||
      setup.registration !== 'registered' ||
      !setup.recipient ||
      !inboxes.length ||
      !this.grantsReady() ||
      (needsAccess && !this.accessConfirmed())
    )
      return Promise.resolve();
    // Capture only the explicitly shown snapshot; never add a newly discovered
    // registration during the write. Existing rights are not silently replaced.
    const grants = [...this.grants()];
    for (const inbox of inboxes)
      if (!grants.some((grant) => grant.inbox === inbox))
        grants.push({ inbox, canMarkRead: false });
    return this.run(async (sequence, generation) => {
      if (needsAccess) {
        if (setup.delivery?.enabled) await this.action('PUT', 'delivery', { enabled: false });
        if (!this.current(sequence, generation)) return;
        this.grantsReady.set(false);
        this.accessConfirmed.set(false);
        await this.request('PUT', `/admin/consumers/${setup.consumerId}/grants`, { grants });
        if (!this.current(sequence, generation)) return;
      }
      await this.action('PUT', 'delivery', { enabled: true });
      if (this.current(sequence, generation)) await this.load(sequence, generation);
      if (this.current(sequence, generation))
        this.notice.set('Доставка новых уведомлений включена. Старую историю не отправляем.');
    });
  }
  protected pause(): Promise<void> {
    return this.run(async (sequence, generation) => {
      await this.action('PUT', 'delivery', { enabled: false });
      if (this.current(sequence, generation)) await this.load(sequence, generation);
    });
  }
  protected test(): Promise<void> {
    return this.run(async (sequence, generation) => {
      const previous = this.setup()?.delivery?.lastTest;
      const requestId = this.newTestConfirmed()
        ? crypto.randomUUID()
        : this.pendingTest() ||
          (previous && ['sending', 'unknown'].includes(previous.outcome)
            ? previous.requestId
            : crypto.randomUUID());
      this.pendingTest.set(requestId);
      this.newTestConfirmed.set(false);
      const receipt = await this.action<TelegramTest>('POST', 'test', { requestId });
      if (!this.current(sequence, generation)) return;
      this.pendingTest.set('');
      await this.load(sequence, generation);
      if (this.current(sequence, generation))
        this.notice.set(
          receipt.outcome === 'sent'
            ? 'Telegram принял тестовое сообщение. Это не подтверждение прочтения.'
            : 'Результат теста сохранён. Неизвестный исход не повторяется автоматически.',
        );
    });
  }
  protected replies(enabled: boolean): Promise<void> {
    const setup = this.setup();
    if (!setup?.consumerId || !this.grantsReady() || (enabled && !this.replyConsent()))
      return Promise.resolve();
    const currentInboxes = new Set(this.inboxes().map((item) => item.inbox));
    const grants = this.grants().map((grant) => ({
      ...grant,
      canCreateTask: enabled && (currentInboxes.has(grant.inbox) || !!grant.canCreateTask),
    }));
    return this.run(async (sequence, generation) => {
      await this.action('PUT', 'replies', { enabled: false });
      if (!this.current(sequence, generation)) return;
      await this.request('PUT', `/admin/consumers/${setup.consumerId}/grants`, { grants });
      if (!this.current(sequence, generation)) return;
      if (enabled) await this.action('PUT', 'replies', { enabled: true });
      this.replyConsent.set(false);
      if (this.current(sequence, generation)) await this.load(sequence, generation);
    });
  }
  protected questionAnswers(enabled: boolean): Promise<void> {
    const setup = this.setup();
    if (
      !setup?.consumerId ||
      !this.grantsReady() ||
      !this.questionGrants().length ||
      (enabled && !this.questionConsent())
    )
      return Promise.resolve();
    const current = new Set(this.questionGrants().map((grant) => grant.inbox));
    const grants = this.grants().map((grant) =>
      current.has(grant.inbox) ? { ...grant, canAnswerQuestions: enabled } : { ...grant },
    );
    return this.run(async (sequence, generation) => {
      this.questionConsent.set(false);
      this.grantsReady.set(false);
      await this.request('PUT', `/admin/consumers/${setup.consumerId}/grants`, { grants });
      if (!this.current(sequence, generation)) return;
      await this.load(sequence, generation);
      if (this.current(sequence, generation))
        this.notice.set(
          enabled
            ? 'Право ответа на вопросы текущих источников разрешено. Доставка и приём сообщений не изменены.'
            : 'Право ответа на вопросы текущих источников отозвано. Ответы на итоги не изменены.',
        );
    });
  }
}
