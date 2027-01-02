# AI Business Engine

[English](README.md)

AI 優先的全端應用程式碼生成平台。開發者用自然語言描述業務，AI 透過 MCP 組合積木。平台驗證同一份規格，再產生可獨立部署的前端、後端、資料庫遷移與測試。

**目前已實作 Rust 規格驗證。** 本儲存庫提供[產品與技術規格](SPEC.md)和[金流展示規格範例](examples/payment-demo.json)。已提供 Builder MCP，尚未串接正式金流。

## 驗證規格

使用支援 Rust 2024 的穩定版工具鏈執行 `cargo test --locked`。目前支援 [JSON Schema 0.1](schema.json) 定義的 SQLite 模擬金流格式，限定台北時區與新台幣整數金額。

```rust
let spec = business_engine::parse(include_str!("examples/payment-demo.json"))?;
assert_eq!(spec["spec_version"], "0.1");
```

已載入的 JSON 可呼叫 `business_engine::validate(&spec)`。結構或引用錯誤會回傳第一個失敗位置的 JSON Pointer 與原因，例如 `/payments/0/entity: unknown entity`。驗證角色可引用的操作後，執行期 MCP 僅允許角色已獲授權的查詢。

當 `payments` 與 `reports` 為空陣列且省略 `seed` 時，生成器改走資料實體模式（可選填 `required`、`unique`、`references` 宣告必填、租戶內唯一鍵與跨實體引用），僅產出 SQLite 遷移、通用 CRUD API 與 Vue 清單表單，不包含訂單、帳本或付款入口。

## 第一個展示情境

> 建立金流管理後台。讓業務查自己的訂單，讓主管查看團隊營收。使用模擬交易展示付款、退款與報表更新，再讓 AI 查詢同一份報表。

1. 開發者用 Builder MCP 建立專案，預覽變更，產生 Rust 與 Vue 原始碼。
2. 展示者執行符合本機平台的執行檔，瀏覽器開啟管理介面。SQLite 儲存可重置的虛構交易，展示時不需要 Docker 或外部資料庫。
3. 展示者模擬付款、重複通知與部分退款，直接核對訂單和報表。
4. 主管透過 Runtime MCP 查詢結果。在相同身分、期間及幣別下，AI 與畫面應取得相同數字。

## 設計重點

| 面向 | 設計方向 |
| --- | --- |
| 業務積木 | 組合資料模型、操作、權限、報表與頁面，跨層檢查欄位引用 |
| 技術選型 | Rust、Axum、Vue 3、TypeScript，SQLite 優先，後續驗證 PostgreSQL |
| AI 操作 | Builder MCP 管理專案，Runtime MCP 依登入身分操作業務，首版使用 stdio |
| 原始碼交付 | 可獨立建置，重新生成時保留手寫程式碼 |
| 安全與驗收 | 預設拒絕、租戶隔離、冪等交易、可重現測試與報表核對 |

設計靈感來自 [AI RPG Engine](https://github.com/chiisen/ai-rpg-engine) 的積木、整體驗證與自動試玩流程。兩個專案各自維護業務規則，企業應用不依賴遊戲引擎。

## Builder MCP

執行 `cargo install --path . --locked` 後使用 `business-engine new payment-demo`，在新目錄內以 `business-engine mcp` 啟動 stdio 服務。也可在空目錄啟動，再呼叫 `init_project`。檔案固定為工作目錄內的 `project.json`。

使用 `get_summary` 讀取規格，`list_blocks` 與 `get_schema` 查詢支援的欄位。呼叫 `validate` 檢查目前規格，或傳入 `spec` 試驗候選版本。以下為 `apply_changes` 的輸入，預設只試算。確認後加上 `"dry_run": false`，所有 JSON Pointer 指向的既有值都替換且驗證通過後才一次寫入。

```json
{"changes":[{"path":"/seed/orders","value":500}]}
```

`preview_diff` 回傳新增、移除、異動清單及 `revision`。將該值傳給 `generate_code`，通過暫存測試後才替換 `generated/`。此目錄由引擎管理，手寫檔案請放在目錄外。若有衝突請先備份並移出手改內容，還原原始生成檔後再試。只在可信任的工作目錄啟動建置，Cargo 可能讀取上層的工具鏈設定。

## SQLite 遷移

展示模板以 rusqlite 0.44 的 bundled SQLite 執行 STRICT 表、外鍵與交易式遷移。評估 SeaORM 2.0.4 的非同步實體映射和 SeaQuery 1.0.2 的跨庫查詢建構後，首版直接用 rusqlite 控制連線 PRAGMA 與 SQLite 特有約束。尚未驗證上述兩套件的跨庫行為。

目前生成單一 orders 實體。新增欄位以可空欄位保留舊資料，刪除與改型別需先備份並人工審查。每次啟動按 user_version 套用缺少的遷移，拒絕較新版本資料庫。

## 執行訂單頁面

生成前請安裝 Node.js 26、npm 與 Rust。將 `generated/` 複製到獨立目錄，於其中執行以下指令。首次建置需要連線下載依賴。

```sh
cd web
npm ci --ignore-scripts
npm run build
cd ..
cargo run --locked
```

開啟終端機列出的本機網址。此版本使用本機 SQLite，展示規格的訂單列表僅供查詢。專案根目錄可用 `cargo build --locked` 後執行 `python3 tests/browser.py`，需要 Playwright Chromium 或以 CHROMIUM_PATH 指定瀏覽器。

## Runtime MCP

展示程式與 Runtime MCP 使用同一份展示 SQLite。以環境變數 `DEMO_ROLE` 選擇模擬身分，執行 `payment-demo mcp`。使用可攜展示資料時，從該工作目錄執行 `payment-demo --portable mcp`。sales 可用 list_orders，manager 另可用 get_revenue_report。此為本機模擬身分。報表支援 1980 年以後台北時間，起日包含，迄日不包含。

`generate_seed` 在記憶體內建立展示資料並回傳核對數字。`launch_preview` 重新從內建模板編譯，在獨立暫存目錄開啟回環預覽，下一次啟動或 stdio 結束時清理。兩者都不接受外部資料庫、端點或憑證。

## 獨立交付

在專案的上層目錄執行 `business-engine build payment-demo`。通過規格驗證、生成、前端建置與 Rust 測試後，本機執行檔放在 `payment-demo/dist/`。首頁內嵌前端、Noto Sans TC 和 SQLite 遷移。散布時附上 `web/FONT-LICENSE.txt`。

呼叫 Builder 的 `export_project` 會在已生成的專案內建立 `export/`，不覆寫既有目錄。匯出僅包含受管理的原始碼、遷移、鎖定檔及建置資源。依「執行訂單頁面」的步驟可從匯出目錄重新建置。

## 展示資料維護

執行檔預設啟動展示並開啟瀏覽器，設定 `DEMO_HEADLESS=1` 可略過自動開啟。固定資料根是使用者家目錄下的 `.ai-business-engine`（Windows 為 `%USERPROFILE%\.ai-business-engine`），也可用絕對路徑的 `BUSINESS_ENGINE_HOME` 指定。展示資料位於 `apps/<專案識別碼>/demo/demo.sqlite`，standalone 資料位於 `apps/<專案識別碼>/standalone/business.sqlite`。工作目錄和執行檔位置變更後會沿用固定資料。相同專案識別碼的成品共用該應用資料。需要獨立資料的副本應使用不同專案識別碼或不同可攜目錄。

如果啟動目錄存在該模式的舊目錄（`.payment-demo` 或 `.payment-standalone`），程式會先停止並提示選擇。用 `payment-demo --portable` 或 `payment-demo --portable standalone` 使用工作目錄的資料。用 `payment-demo --user-data` 或 `payment-demo --user-data standalone` 明確使用固定目錄。即使兩處已有資料也要明確選擇，程式保留兩處資料供使用者處理。

停止連接同一展示庫的程式和 MCP 後執行以下指令。維護可攜資料時，在 `demo` 前加上 `--portable`。工作目錄有舊資料但要維護固定庫時，在 `demo` 前加上 `--user-data`。

- `payment-demo demo --backup` 建立一致的 backup.sqlite。既有備份須先移出。
- `payment-demo demo --reset` 顯示目標後，輸入 YES 才用固定種子重建。
- `payment-demo demo --restore` 確認後還原同版備份。還原前檢查展示識別、完整性與外鍵，還原後核對筆數和金額。

## 原生成品驗收

Native 工作流程可手動執行。Linux x64、Windows x64 和 macOS ARM64 分別在對應 runner 編譯並執行，通過後才封裝。版本標籤須三者成功，且 release 環境已設定必要審核者，經核准後才建立發行草稿。未設定時禁止發行。

Windows ARM64 需先驗證原生 Rust、Node 和瀏覽器工具鏈。macOS x64 需可用的 Intel runner。Linux ARM64 需配合 ARM64 瀏覽器與原生套件。這三項尚未列入驗收，不以交叉編譯作為執行證據。

## 營收匯出

在 revenue 報表加入 `"export":["csv","xlsx"]` 並個別授予角色 `revenue.read` 與 `revenue.export`。下載使用 `GET /revenue/csv?start=2026-01-31&end=2026-02-02` 或將 csv 改成 xlsx。系統重查授權每日總額，最多 3,660 列，超出請縮小期間。檔案省略訂單識別碼及個資，稽核表僅記錄操作識別、格式與筆數等必要資訊。

`payment-demo standalone` 使用獨立的單機資料目錄，從空庫啟動，限 sales 身分。成品會核對資料庫的模式識別。可選的 server 建置與設定見 [PostgreSQL 文件](POSTGRES.md)，缺少設定時會停止。

## Studio

直接執行 `business-engine`（或 `business-engine platform`）可啟動獨立平台入口，顯示首頁儀表板、建立／開啟專案、最近專案與系統設定。尚未開放的模組於導覽明確標示「尚未開放」，`payment-demo` 仍維持為可獨立執行的展示成品。平台預設將偏好與最近專案存於使用者目錄下的 `.ai-business-engine/preferences.sqlite`（可用 `BUSINESS_ENGINE_HOME` 指定資料目錄，或用 `BUSINESS_ENGINE_STUDIO_PREFERENCES` 指定偏好資料庫）。

平台的資料庫面板管理目前專案目錄中的可攜資料。固定目錄的展示資料由成品命令列備份、重置與還原。Builder 與 Studio 的預覽資料庫使用各自的暫存目錄。

在展示專案目錄執行 `business-engine studio`，以拖拉或上移、下移調整首頁積木。統計卡片與趨勢圖可選擇實收、退款或淨收款。預覽使用隔離的種子資料與相同 Vue 元件。儲存僅更新規格，不覆寫生成成品。偵測到其他工具已儲存的版本時會拒絕寫入，請重新啟動編輯器讀取最新版本。測試時以 `node templates/web/studio-check.mjs 預覽網址` 驗證拖拉、綁定與版本衝突，僅在拋棄式專案執行此測試。

在 Studio 或本機管理介面開啟「系統設定」，可選擇跟隨系統、淺色或深色，以及繁體中文或英文。首次使用跟隨系統並顯示繁體中文。切換會保留開啟的專案、訂單篩選、分頁與未儲存內容。語系資源內嵌在成品，可離線使用。

Studio 偏好預設存於使用者目錄下的 `.ai-business-engine/preferences.sqlite`，同一使用者的 Studio 專案共用。可用 `BUSINESS_ENGINE_STUDIO_PREFERENCES` 指定其他檔案。生成的本機應用將偏好存於各模式的資料目錄，並與交易資料分開。

新增介面語言時，依序更新三處並執行 `npm run build` 驗證翻譯鍵齊全：

1. 在 `templates/web/i18n.ts` 的 `messages` 加入語系字典（編譯期會以 `Record<Message, string>` 檢查缺鍵，執行期缺少譯文時仍回退 `zh-TW`），並在 `languages` 與 `setLanguage` 加入該語系代碼。
2. 在 `templates/src/preferences.rs` 的 `Language` 列舉加入對應序列化值，讓本機偏好 API 接受新語言代碼。
3. 重新生成或建置成品，確保語系資源隨 Vite 內嵌，並於 `templates/web/browser.mjs` 與 `templates/web/studio-check.mjs` 補上切換、回退與窄螢幕檢查。


Builder 維護工具可用 `find_references` 搭配 `target`（如 orders.amount）查詢引用位置，或用 `diagnose` 傳入候選 `spec` 查看第一個錯誤與修正建議。每次寫入前保留一份 .undo.json。`undo` 會驗證版本並預覽還原後的差異，不改資料庫。無參數的 `build_release` 僅建置本機 release，不發布。

在 `runtime_mcp.tools` 明列進階工具才會開放。get_order 使用訂單範圍並遮罩識別碼。get_dashboard、compare_periods、get_payment_statistics、list_failed_payments、get_reconciliation_report 使用報表範圍，基期零時成長率為 null。對帳僅核對指定期間的本機模擬帳務與交易嘗試，沒有供應商查單。export_report 還需獨立匯出授權，傳入 period 與 format，回傳檔案位元組。

## 模擬退款申請

將 request_refund 加入 runtime_mcp.tools，授予申請角色 orders.list 與 checkout.request_refund，另設 reviewer 角色授予 checkout.review。以 order、request_key、amount 和 currency 建立申請。金額、交易和幣別不能原地修改，需另送新單。申請 15 分鐘有效。Runtime 不提供核准或執行工具。

在獨立互動終端執行 `payment-demo review 申請編號`，核對交易與金額後輸入 APPROVE 或 REJECT。此入口只變更申請與稽核狀態，不自動執行退款。展示角色以本機程序模擬，無法作為正式人員身分證明。

## 授權條款

引擎本體採雙授權，可自行選擇 [Apache License 2.0](LICENSE-APACHE) 或 [MIT License](LICENSE-MIT)。

範本、範例、`src/stdio.rs`，以及引擎寫入你的專案與生成應用的程式碼，另可依 [MIT-0](LICENSE-MIT-0) 使用，不需署名。第三方素材沿用其原本授權。

除非你另行明確聲明，任何依 Apache-2.0 定義有意提交納入本專案的貢獻，均依上述方式授權（所列部分包含 MIT-0），不附加其他條款。
