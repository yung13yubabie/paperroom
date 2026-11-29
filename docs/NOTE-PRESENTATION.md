# 正文與介面驗收
- 一般閱讀維持單一置中欄，正文在大螢幕不無限加寬。次要資訊、標題、操作列、正文、儲存提示分層，底部留空間，導覽與正文不爭搶同一欄位。
- 在文字前後留空行，用 Ctrl+V 貼 PNG / Windows 點陣圖。圖片在閱讀和對照中的正文游標位置顯示，前後都能有文字。對照在寬窗左右並列、窄窗上下堆疊；關閉不重刷編輯區，保留焦點及原生復原記錄。
- 對照使用已儲存的正文更新，未使用新計時器。原圖走工作區本機附件儲存，正文放內容指紋。關閉對照、離開到白板時清除隱藏預覽；沒有網路圖片。閱讀圖像會縮尺寸、顯示有上限；目前不支援直接拖放或選取編輯畫面中的圖片物件。
- 只在切換「全部／已標星／垃圾桶」時淡出新選中按鈕的邊框。約 144 ms，不改布局、不截獲鍵盤、不在視窗靜置時繼續刷新。Windows 關閉動畫、開啟高對比或最小化時不播放。
- 可在 100%／150%／200% DPI，窄窗、普通窗、最大化，依序驗證標題、操作列、分隔線和正文不重疊；焦點用 Tab 走得到。關閉動畫後仍應有一樣清楚的選中狀態。
- 採用 [Motion](https://motion.dev/docs/react-accessibility) 的動作偏好概念與 [Anime.js](https://animejs.com/documentation/engine/engine-parameters/pauseondocumenthidden/) 的隱藏時停止概念，未安裝兩者。 [Remotion](https://www.remotion.dev/docs/api) 的時間軸屬於內容輸出工具，不在筆記內建常駐播放器。

## Windows 實際操作
在隔離、可互動的 Windows 桌面跑 `pwsh -STA -File scripts/windows-note-image-paste.ps1`，傳入 EXE、SHA-256、新證據目錄以及 `-RequireDraftPreview`。驗收使用真正的剪貼簿和 Ctrl+V，核對對照、閱讀、重啟後彩色圖像與其上下文字，截圖只使用合成內容。另有 `-RequireEditableImage` 可把直接在文字輸入面內顯示圖片設為硬門檻；本版未宣稱通過該門檻。
