import "@fontsource-variable/inter/wght.css";
import { createRoot } from "react-dom/client";

import { App } from "./App.tsx";
import { bridge } from "./bridge.ts";
import { Card } from "./Card.tsx";
import { Edge } from "./Edge.tsx";
import "./style.css";
import { followTip } from "./tip.ts";
import { look, speak } from "./words.ts";

const ready = await bridge();
const settings = await ready.settings();
speak(settings.language);
look(settings.theme);
followTip();
createRoot(document.getElementById("window")!).render(ready.isCard ? <Card bridge={ready} /> : ready.isEdge ? <Edge bridge={ready} /> : <App bridge={ready} first={settings} />);
