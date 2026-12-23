import { Plugin, usePlugin } from "@opencode/plugin/tui";
import { TextAttributes } from "@opentui/core";
import { createEffect, createSignal, onCleanup } from "solid-js";
import { Watch } from "./watch-rpc.mjs";
import { createWatchController } from "./watch-controller.mjs";

export default Plugin.define({
  id: "ainbox.tui",
  setup(context) {
    // Native 2.2.7 supplies {} here even when the server part has enabled:true.
    // Loading this TUI part opts into the control, NOT into publishing. Only an
    // addressed server RPC read can make it ready; disabled/unavailable sources
    // cannot register watch handlers or authorize a toggle.
    function WatchControl(props: { sessionID: string }) {
      const ctx = usePlugin();
      const controller = createWatchController({
        // Read the current client at call time, including after server reconnection.
        call: (method, input, options) => ctx.client.rpc(Watch)[method](input, options),
        changed: value => setState(value),
      });
      const [state, setState] = createSignal(controller.snapshot());
      const [hovered, setHovered] = createSignal(false);
      const scope = () => {
        const sessionID = props.sessionID;
        const info = ctx.data.session.get(sessionID);
        const directory = info?.location?.directory;
        const workspaceID = info?.location?.workspaceID;
        // No default/global/last-active location or session fallback.
        return info?.id === sessionID && typeof directory === "string" && directory.length > 0 &&
          (workspaceID === undefined || typeof workspaceID === "string")
          ? { sessionID, location: { directory, ...(workspaceID === undefined ? {} : { workspaceID }) } } : null;
      };
      createEffect(() => { void controller.select(scope()); });
      const exact = () => !!scope() && JSON.stringify(state().scope) === JSON.stringify(scope());
      const active = () => {
        const route = ctx.ui.router.current();
        return route.type === "session" && route.sessionID === props.sessionID;
      };
      const activate = () => {
        if (!active() || !exact()) return;
        return state().status === "ready" ? controller.toggle() : controller.refresh();
      };
      const interactive = () => active() && exact() && !["loading", "pending"].includes(state().status);
      const highlighted = () => hovered() && interactive();
      ctx.keymap.layer(() => ({
        mode: "global",
        commands: [{
          id: "ainbox.watch.toggle", group: "AInbox", palette: true,
           title: state().status === "ready" ? "AInbox: режим завершений — наследовать / уведомлять / не уведомлять" : "AInbox: перечитать состояние уведомлений",
          enabled: interactive,
           run: activate,
         }, {
           id: "ainbox.watch.refresh", group: "AInbox", palette: true,
           title: "AInbox: перечитать общую настройку и режим сессии",
           enabled: interactive,
           run: () => { if (active() && exact()) return controller.refresh(); },
         }],
      }));
      onCleanup(() => controller.dispose());
      const status = () => !exact() ? "Недоступно: адрес сессии неизвестен" : ({ unavailable: "Недоступно: адрес сессии неизвестен", loading: "Чтение…",
         pending: "Ожидаем подтверждение…", failed: "Ошибка чтения", ready: state().value?.mode === "inherit"
           ? `Наследовать · ${state().value?.globalEnabled === null ? "общая настройка недоступна" : state().value?.enabled ? "включено" : "выключено"}`
           : state().value?.mode === "on" ? "Уведомлять" : "Не уведомлять" })[state().status];
      return <box flexDirection="column" marginBottom={1}>
        <text selectable={false}
          fg={interactive() ? ctx.theme.text.base : ctx.theme.text.muted}
          bg={highlighted() ? ctx.theme.background.raised.high : "transparent"}
          attributes={highlighted() ? TextAttributes.UNDERLINE : 0}
          onMouseOver={() => setHovered(true)} onMouseOut={() => setHovered(false)}
          onMouseDown={event => {
          if (event.button !== 0 || !active()) return;
          event.preventDefault(); event.stopPropagation();
          void activate();
         }}>{exact() && state().value?.mode === "inherit" ? "[-]" : exact() && state().value?.enabled ? "[x]" : exact() && state().value ? "[ ]" : "[?]"} Уведомлять о завершении</text>
        <text>AInbox · {status()}</text>
        {state().notice && <text>{state().notice}</text>}
      </box>;
    }
    return context.ui.slot({ prepend: "sidebar.content", render: props => <WatchControl sessionID={props.sessionID} /> });
  },
});
