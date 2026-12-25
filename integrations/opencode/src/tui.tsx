import { Plugin, usePlugin } from "@opencode/plugin/tui";
import { TextAttributes } from "@opentui/core";
import { createEffect, createSignal, onCleanup } from "solid-js";
import { Watch } from "./watch-rpc.mjs";
import { createWatchController } from "./watch-controller.mjs";
import { openWatchMenu } from "./watch-menu.mjs";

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
      const globalController = createWatchController({ global: true,
        call: (method, input, options) => ctx.client.rpc(Watch)[method](input, options),
        changed: value => setGlobalState(value),
      });
      const [globalState, setGlobalState] = createSignal(globalController.snapshot());
      const [hovered, setHovered] = createSignal(false);
      let sessionPressed = false;
      let globalPressed = false;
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
      createEffect(() => { void controller.select(scope()); void globalController.select(scope()); });
      const exact = () => !!scope() && JSON.stringify(state().scope) === JSON.stringify(scope());
      const active = () => {
        const route = ctx.ui.router.current();
        return route.type === "session" && route.sessionID === props.sessionID;
      };
      const activate = () => openWatchMenu({ controller, select: options => ctx.ui.dialog.select(options), active: () => active() && exact() });
      const activateGlobal = async () => {
        await openWatchMenu({ controller: globalController, global: true,
          select: options => ctx.ui.dialog.select(options), active: () => active() && exact() });
        if (active() && exact()) await controller.refresh();
      };
      const interactive = () => active() && exact() && !["loading", "pending"].includes(state().status);
      const highlighted = () => hovered() && interactive();
      ctx.keymap.layer(() => ({
        mode: "global",
        commands: [{
          id: "ainbox.watch.toggle", group: "AInbox", palette: true,
           title: `AInbox: итоги этой сессии · ${state().status === "ready" ? ({ inherit: "наследовать", on: "включено", off: "выключено" })[state().value.mode] : "недоступно"}`,
          enabled: interactive,
           run: activate,
          }, {
            id: "ainbox.watch.global", group: "AInbox", palette: true,
             title: `AInbox: итоги всех проектов · ${globalState().status === "ready" ? globalState().value.enabled ? "включено" : "выключено" : "недоступно"}`,
            enabled: () => interactive() && !["loading", "pending"].includes(globalState().status),
            run: activateGlobal,
          }, {
           id: "ainbox.watch.refresh", group: "AInbox", palette: true,
           title: "AInbox: перечитать общую настройку и режим сессии",
           enabled: interactive,
            run: () => { if (active() && exact()) return Promise.all([controller.refresh(), globalController.refresh()]); },
         }],
      }));
      onCleanup(() => { controller.dispose(); globalController.dispose(); });
      const status = () => !exact() ? "Недоступно: адрес сессии неизвестен" : ({ unavailable: "Недоступно: адрес сессии неизвестен", loading: "Чтение…",
         pending: "Ожидаем подтверждение…", failed: "Ошибка чтения", ready: state().value?.mode === "inherit"
           ? `Наследовать · ${state().value?.globalEnabled === null ? "общая настройка недоступна" : state().value?.enabled ? "включено" : "выключено"}`
           : state().value?.mode === "on" ? "Уведомлять" : "Не уведомлять" })[state().status];
      return <box flexDirection="column" marginBottom={1}>
        <text selectable={false}
          fg={interactive() ? ctx.theme.text.base : ctx.theme.text.muted}
          bg={highlighted() ? ctx.theme.background.raised.high : "transparent"}
          attributes={highlighted() ? TextAttributes.UNDERLINE : 0}
          onMouseOver={() => setHovered(true)} onMouseOut={() => { sessionPressed = false; setHovered(false); }}
          onMouseDown={event => {
            sessionPressed = event.button === 0 && interactive();
            if (sessionPressed) { event.preventDefault(); event.stopPropagation(); }
          }}
          onMouseUp={event => {
            const pressed = sessionPressed; sessionPressed = false;
            if (event.button !== 0 || !pressed || !interactive()) return;
            // Opening on down lets the new dialog dismiss itself on this release.
            event.preventDefault(); event.stopPropagation(); void activate();
         }}>Итоги: эта сессия · {exact() && state().value?.mode === "inherit" ? "[-]" : exact() && state().value?.mode === "on" ? "[x]" : exact() && state().value ? "[ ]" : "[?]"}</text>
         <text selectable={false} fg={interactive() ? ctx.theme.text.base : ctx.theme.text.muted}
          onMouseOut={() => { globalPressed = false; }}
           onMouseDown={event => {
             globalPressed = event.button === 0 && interactive() && !["loading", "pending"].includes(globalState().status);
             if (globalPressed) { event.preventDefault(); event.stopPropagation(); }
           }}
           onMouseUp={event => {
             const pressed = globalPressed; globalPressed = false;
             if (event.button !== 0 || !pressed || !interactive() || ["loading", "pending"].includes(globalState().status)) return;
             event.preventDefault(); event.stopPropagation(); void activateGlobal();
           }}>Итоги: все проекты · {globalState().status === "ready" ? globalState().value.enabled ? "[x]" : "[ ]" : "[?]"}</text>
        <text>AInbox · {status()}</text>
        {state().notice && <text>{state().notice}</text>}
        {globalState().notice && <text>{globalState().notice}</text>}
      </box>;
    }
    return context.ui.slot({ prepend: "sidebar.content", render: props => <WatchControl sessionID={props.sessionID} /> });
  },
});
