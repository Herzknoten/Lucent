import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";
import { startBlinkClock } from "./lib/blink";
import { hydrateWebState, startWebStateMirror } from "./lib/portable";

startBlinkClock();

// The main bar's page is `?window=dock`; an extra bar's has `&extra=1` as well. (Until build 236 this only matched no
// `window` at all, so the mirror never ran and an import was applied again at every start.)
const params = new URLSearchParams(window.location.search);
const isDock = (params.get("window") ?? "dock") === "dock" && !params.has("extra");
await hydrateWebState(isDock);
if (isDock) startWebStateMirror();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
