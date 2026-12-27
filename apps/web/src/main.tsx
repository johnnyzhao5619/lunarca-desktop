import { createRoot } from "react-dom/client";
import "./styles/index.css";
import { language } from "./i18n/i18n";
import { blockStrayFileDrops } from "./lib/stray-file-drops";
import { installTrustedTypesPolicy } from "./lib/trusted-types";
import { applyTheme, storedTheme } from "./lib/theme";
import { App } from "./app/App";

document.documentElement.lang = language;
applyTheme(storedTheme());
installTrustedTypesPolicy();
blockStrayFileDrops();

const root = document.getElementById("root");
if (root) createRoot(root).render(<App />);
