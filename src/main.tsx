import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";
import { startBlinkClock } from "./lib/blink";
import { hydrateWebState, startWebStateMirror } from "./lib/portable";

startBlinkClock();

const isDock = !new URLSearchParams(window.location.search).get("window");
await hydrateWebState(isDock);
if (isDock) startWebStateMirror();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
