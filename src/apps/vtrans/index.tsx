import type { AppModule } from "../types";
import { VideoTranslateView } from "./VideoTranslate";

/** App Video Translate: link / file → phụ đề (có sẵn hoặc Vosk offline) → dịch → video có chữ dịch. */
const vtransApp: AppModule = {
  View: VideoTranslateView,
};

export default vtransApp;
