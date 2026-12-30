import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { install } from "./capture.mjs";

export default function prospector(pi: ExtensionAPI) {
  install(pi);
}
