import { Rpc } from "@opencode/plugin/rpc";
import { watchContract } from "./watch-contract.mjs";

export const Watch = Rpc.define(watchContract);
