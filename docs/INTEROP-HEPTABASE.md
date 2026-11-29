# Heptabase 操作驗收

[返回三款互通驗收](INTEROP-ACCEPTANCE.md)

## 已實裝且驗證

| 操作 | 驗收範圍 |
| --- | --- |
| 在紙間多張白板放置同一筆記並開回來源 | 紙間本機以同一筆記 ID 表示放置；可從筆記定位白板卡片，也可從卡片查看其他白板位置及其完整階層，再雙擊開啟原筆記。[本機操作](UNIFIED-WORKSPACE.md) |
| 開啟有獨立標準 Canvas 的 Markdown ZIP | 合成 ZIP 驗過路徑對應、多處放置、原始畫布以及備份復原。範圍是 [JSON Canvas](https://jsoncanvas.org/spec/1.0/) 的對應欄位。[實測](https://github.com/yung13yubabie/paperroom/actions/runs/45761722174/job/139713033401) |
| 從檔案卡和群組背景另存原始圖片 | 合成 ZIP 使用不同資料夾內的同名 PNG，透過實際右鍵分別另存。隔離還原後和原檔位元相同。[原生驗收](https://github.com/yung13yubabie/paperroom/actions/runs/45765855523/job/139727549909) |
| 用完整工作區備份保留本機白板、附件及卡位 | 已測同包白板、節點與附件，備份在隔離工作區重開後維持身分和來源。[白板與附件](https://github.com/yung13yubabie/paperroom/actions/runs/45763582824/job/139720173418) |
| 由原有卡片建立子白板並定位上層卡位 | 本機建立子白板時擺入原筆記 ID，原白板和其他白板仍共用筆記。返回會定位上層保存的子白板卡位。[本輪驗收流程](../scripts/windows-native-child-board.ps1) |
| 選取多張現有卡片收進新子白板 | 從本機選取卡片建立子白板並搬移放置，保留筆記、附件、完整分區及選內連線。會切斷連線或分區時拒絕，避免留下半成品。 [同一工作區操作](UNIFIED-WORKSPACE.md) |
| 將子白板卡片展回上層 | 可從目前子白板先確認再搬回上層，保留同一子白板入口、卡片身分及其內部關係。遇到重複或上層位置衝突則不套用。 [驗收腳本](../scripts/windows-rollup-board-recovery.ps1) |

### 複製一組卡片到另一張白板

在原生白板按住 Ctrl 選取卡片，再從「白板操作」選「將選取的卡片與配置複製到另一張白板…」。依編號選擇目的白板，輸入水平與垂直位移，再確認。來源和目的白板上的卡片共用同一篇筆記及附件；連線和分區可分別整理。請選取完整分區及連線兩端。有重複卡片、同名分區或位置衝突時，請先調整選取或位移。這個操作適用於紙間的原生白板。

### 從原生白板卡片找到集合資料列

在卡片上按右鍵，選「在集合中定位這張卡片…」。清單會列出這篇筆記加入的一般集合、集合編號和各自的狀態。選好後，看板會捲到該筆資料列；要開啟正文，請從集合選單選「開啟資料列…」，按同一筆記編號選取。搜尋或篩選用的具名檢視會保留原設定。動態 Bases 的查詢結果不列入。若卡片離開白板或所選成員狀態已變動，請重新從卡片選取。

## 已實裝待真實來源

- **檔案 → 檢查 Heptabase All-Data ZIP（唯讀）** 直接檢查 ZIP 中單一 `All-Data.json`，不用解壓，也不經 JSON Canvas。檢查卡片、白板、位置、同板連線、檔案記錄與未辨識的頂層欄位；不會以同名標題猜配，不讀附件內容，且不寫入工作區。唯讀檢查使用檔案尋址，可讀取不超過 2 GiB 的單一 ZIP；中央目錄最多 8 MiB、15,000 項，資料 JSON 解壓後最多 8 MiB，已辨識集合合計最多 50,000 筆。不會展開附件、內嵌 ZIP 或放寬其他匯入功能的大小限制。檔案若正在匯出或同步，請等完成再檢查。支援一般 ZIP 或帶固定長度結尾的單卷 ZIP64；不接受分卷、含額外結尾欄位的 ZIP64 或不符合目錄邊界的檔案。
- [官方說明](https://support.heptabase.com/en/articles/10364279-business-sustainability-and-data-portability)只證明備份包含此 JSON；欄位辨識參考[公開轉換器的固定版本](https://github.com/memocubee/heptabase-to-obsidian-canvas/blob/dddb3ab08ad08a647fc2e77c063f21d6d6999882/heptabase_to_obsidian.py#L171-L315)，並非原廠規格。以紙間自建 ZIP 測試解析及 ID 配對，尚未用原廠 ZIP 或 Windows 10／11 介面驗收。此入口不還原筆記、白板或檔案。

- 可匯入原廠備份中可辨認的 Markdown 部分。合成包已驗，待用獲准的原廠備份核對實際檔名、巢狀頁、附件及正文。[Heptabase 資料可攜性](https://support.heptabase.com/en/articles/10364279-business-sustainability-and-data-portability)

## 未實裝

- 透過原廠 `All-Data.json` 匯入內容或重建原廠白板關係、完整 Space、歷史。標準 Canvas 另有獨立入口。
- 官方備份對所有私有卡片型別、圖表、原廠標籤和應用程式狀態的完整相容。

## 離線不可實現的雲端服務

- 邀請 Space 分享、權限、多人即時白板編輯和提供外部閱讀的即時發佈連結。[協作與權限](https://support.heptabase.com/en/articles/10510497-collaboration-and-permissions) · [發佈白板](https://support.heptabase.com/en/articles/12121546-publish-a-whiteboard)

在紙間的原生白板上，以右鍵點選卡片，再選「定位連線另一端…」。清單列出同一張白板上與這張卡片相連的筆記，並附上筆記編號，方便分辨同名卡片。選取後畫面會定位到該卡；雙擊可開啟正文。這類連線可以從任一端查看。
