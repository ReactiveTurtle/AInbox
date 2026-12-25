// Native dialog orchestration without host imports, also exercised by isolated tests.
export async function openWatchMenu({ controller, select, global = false, active }) {
  if (!active()) return;
  await controller.refresh();
  const before = controller.snapshot();
  if (!active() || before.status !== "ready" || !before.scope || !before.value) return;
  const choice = await select(global ? {
    title: "Итоги выполнения — все проекты",
    current: before.value.enabled ? "on" : "off",
    options: [
      { title: "Уведомлять", value: "on", description: "Итоги выполнения во всех проектах" },
      { title: "Не уведомлять", value: "off", description: "Явное ON сессии остаётся исключением" },
    ],
  } : {
    title: "Итоги выполнения — эта сессия",
    current: before.value.mode,
    options: [
      { title: "Наследовать", value: "inherit", description: "Общая настройка плагина OpenCode" },
      { title: "Уведомлять", value: "on", description: "Итог каждого выполнения в этой сессии" },
      { title: "Не уведомлять", value: "off", description: "Вопросы эта настройка не отключает" },
    ],
  });
  if (choice === undefined || !active()) return;
  const now = controller.snapshot();
  // Never apply a stale popup's selection to a newly mounted/selected session.
  if (now.status !== "ready" || JSON.stringify(now.scope) !== JSON.stringify(before.scope) || now.value?.revision !== before.value.revision) return;
  if (global) {
    if (["on", "off"].includes(choice)) await controller.setEnabled(choice === "on");
  } else if (["inherit", "on", "off"].includes(choice)) await controller.setMode(choice);
}
