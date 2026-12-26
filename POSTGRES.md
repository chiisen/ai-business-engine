# PostgreSQL 相容性驗證

在專用測試資料庫設定 libpq 連線環境，安裝 psycopg[binary] 3.3.11 並執行 `python3 tests/parity.py`。測試建立隨機名稱的資料表，結束時移除。請勿使用正式資料庫。

2026-12-26 在 macOS ARM64 以 PostgreSQL 18.7（僅 Unix socket）及 SQLite 3.53.1 實測。四個工作執行緒並行重送三筆事件。兩庫保留相同 UUID、UTC 秒與整數金額。台北時間 1 月 31 日實收 1,200 元、2 月 1 日退款 300 元。另核對 UTC 2 月 1 日零時的邊界事件。

SQLite STRICT 以 TEXT 保存 UUID 與 UTC，使用單一寫入者及有限鎖等待。台灣 1980 年後以 +08:00 分日。PostgreSQL 使用 UUID、TIMESTAMPTZ、BIGINT，透過 AT TIME ZONE 套用時區。SUM(BIGINT) 回傳 NUMERIC，轉回金額前須檢查範圍。兩者都用唯一鍵與 ON CONFLICT 去重。PostgreSQL 並行退款應鎖定訂單列再計算餘額，避免不同交易同時取得舊額度。

本實驗僅驗證事件語意。正式支援前須驗證版本化遷移、停止寫入與復原、最小權限、列級安全政策及連線重用時的租戶隔離。

## 離線搬遷與授權

請在隔離環境用 libpq 設定指定空的目標資料庫與獨立 schema。搬遷帳號僅供維護，不得交給應用。停止來源與目的端寫入，確認來源檔、目的庫及備份可用空間，執行 `python3 postgres/transfer.py 來源.sqlite 新備份.sqlite`。工具依版本順序套用 SQL，取得 SQLite 寫入鎖後備份，檢查外鍵和完整性，於同一 PostgreSQL 交易逐表匯入並比對筆數與各幣別金額。限標準展示欄位，新增欄位需先補映射。失敗時清除目的端未提交資料，來源不變，確認原庫可讀後恢復原服務。失敗時留下的備份須另行驗證。

切換前以無 SUPERUSER、無 BYPASSRLS、非資料表擁有者的專用角色建立 principals 映射，只授予所需的 SELECT 與 schema USAGE。不同租戶使用獨立資料庫角色，設定僅在交易內生效的 app.tenant。禁止讓應用角色切換至其他角色。先核對每租戶訂單、跨月淨額及權限拒絕，再切換流量。切換後如已有新寫入，須先停止並核對差異，不得直接以舊資料覆寫。

`python3 postgres/check.py` 在專用測試叢集建立一次性角色與 schema，演練失敗回滾、重新匯入、同一連線跨租戶重用。測試管理帳號需 CREATE ROLE。此工具提供資料層與轉移驗證，生成的展示執行檔仍只使用 SQLite。

## 唯讀伺服器模式

匯出後先完成前端建置，再執行 `cargo build --features server --locked`。預設成品不含 server 功能。以 `payment-demo server` 啟動，僅提供 HTTPS GET /revenue，依幣別回傳租戶累計淨額字串。沒有交易端點。此版限 Unix 本機 PostgreSQL socket，身分由資料庫端驗證。部署時使用受保護的 socket 目錄與 peer 身分驗證，禁止信任任意本機帳號。

- ABE_LISTEN 指定 IP 與連接埠。ABE_TLS_CERT、ABE_TLS_KEY 指向限制權限的 PEM 檔案。
- ABE_PG_SOCKET、ABE_DATABASE、ABE_DB_USER 對應專用唯讀帳號，須受 ledger RLS 限制，且無寫入權。
- ABE_ISSUER、ABE_AUDIENCE、ABE_SUBJECT、ABE_OIDC_PUBLIC_KEY 指定單一受信任身分與驗章公鑰檔。由上游 OIDC 供應商簽發 RS256 存取權杖，須含 revenue.read scope 與五分鐘內的 auth_time。輪替公鑰時需更新檔案並重啟。
- 每個程序每分鐘上限 60 次。僅記錄操作結果，啟動錯誤不印出連線參數。未做正式 IdP 或多節點部署驗收。

使用專用測試叢集與 psycopg 3.3.11、PyJWT[crypto] 2.15.1、OpenSSL 執行 `python3 postgres/server_check.py 成品路徑`，測試僅建立暫時資料庫、帳號和憑證，需測試叢集管理權限。
