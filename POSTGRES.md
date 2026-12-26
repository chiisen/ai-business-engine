# PostgreSQL 相容性驗證

在專用測試資料庫設定 libpq 連線環境，安裝 psycopg[binary] 3.3.11 並執行 `python3 tests/parity.py`。測試建立隨機名稱的資料表，結束時移除。請勿使用正式資料庫。

2026-12-26 在 macOS ARM64 以 PostgreSQL 18.7（僅 Unix socket）及 SQLite 3.53.1 實測。四個工作執行緒並行重送三筆事件。兩庫保留相同 UUID、UTC 秒與整數金額。台北時間 1 月 31 日實收 1,200 元、2 月 1 日退款 300 元。另核對 UTC 2 月 1 日零時的邊界事件。

SQLite STRICT 以 TEXT 保存 UUID 與 UTC，使用單一寫入者及有限鎖等待。台灣 1980 年後以 +08:00 分日。PostgreSQL 使用 UUID、TIMESTAMPTZ、BIGINT，透過 AT TIME ZONE 套用時區。SUM(BIGINT) 回傳 NUMERIC，轉回金額前須檢查範圍。兩者都用唯一鍵與 ON CONFLICT 去重。PostgreSQL 並行退款應鎖定訂單列再計算餘額，避免不同交易同時取得舊額度。

本實驗僅驗證事件語意。正式支援前須驗證版本化遷移、停止寫入與復原、最小權限、列級安全政策及連線重用時的租戶隔離。

## 離線搬遷與授權

請在隔離環境用 libpq 設定指定空的目標資料庫與獨立 schema。搬遷帳號僅供維護，不得交給應用。停止來源與目的端寫入，確認來源檔、目的庫及備份可用空間，執行 `python3 postgres/transfer.py 來源.sqlite 新備份.sqlite`。工具依版本順序套用 SQL，取得 SQLite 寫入鎖後備份，檢查外鍵和完整性，於同一 PostgreSQL 交易逐表匯入並比對筆數與各幣別金額。限標準展示欄位，新增欄位需先補映射。失敗時清除目的端未提交資料，來源不變，確認原庫可讀後恢復原服務。失敗時留下的備份須另行驗證。

切換前以無 SUPERUSER、無 BYPASSRLS、非資料表擁有者的專用角色建立 principals 映射，只授予所需的 SELECT 與 schema USAGE。不同租戶使用獨立資料庫角色，設定僅在交易內生效的 app.tenant。禁止讓應用角色切換至其他角色。先核對每租戶訂單、跨月淨額及權限拒絕，再切換流量。切換後如已有新寫入，須先停止並核對差異，不得直接以舊資料覆寫。

`python3 postgres/check.py` 在專用測試叢集建立一次性角色與 schema，演練失敗回滾、重新匯入、同一連線跨租戶重用。測試管理帳號需 CREATE ROLE。此工具提供資料層與轉移驗證，生成的展示執行檔仍只使用 SQLite。
