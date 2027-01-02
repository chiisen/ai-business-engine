"""Build and run each exported application outside its Builder workspace."""
import hashlib
import http.cookiejar
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = '.exe' if os.name == 'nt' else ''
ENGINE = ROOT / ('target/debug/business-engine' + SUFFIX)
NPM = 'npm.cmd' if os.name == 'nt' else 'npm'
CASES = {
    'payment-demo': ('manager', '/orders'),
    'crm': ('sales', '/entities/customers'),
    'inventory': ('manager', '/entities/products'),
    'inventory_mapped': ('manager', '/entities/items'),
    'erp': ('operator', '/entities/sales_orders'),
    'hr': ('hr', '/entities/employees'),
    'booking': ('admin', '/entities/resources'),
}


def tool_version(command):
    try:
        return subprocess.check_output([command, '--version'], text=True).strip()
    except (OSError, subprocess.SubprocessError):
        return 'unknown'


def matrix_test_source(project):
    crate = project.replace('-', '_')
    template = (ROOT / 'tests/generated/matrix.rs').read_text(encoding='utf8')
    return f'extern crate {crate} as matrix_app;\n' + template


def self_test():
    template = (ROOT / 'tests/generated/matrix.rs').read_text(encoding='utf8')
    for name in CASES:
        spec = json.loads((ROOT / 'examples' / (name + '.json')).read_text(encoding='utf8'))
        source = matrix_test_source(spec['project'])
        crate = spec['project'].replace('-', '_')
        assert source == f'extern crate {crate} as matrix_app;\n' + template
    mapped = json.loads((ROOT / 'examples/inventory_mapped.json').read_text(encoding='utf8'))
    assert mapped['project'] == 'inventory-mapped'
    assert 'mod inventory_mapped {' in template
    assert matrix_test_source(mapped['project']).startswith(
        'extern crate inventory_mapped as matrix_app;\n')


def digest(directory):
    return {path.relative_to(directory).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in directory.rglob('*') if path.is_file()}


def generate(root, spec):
    source = root / 'project.json'
    source.write_text(json.dumps(spec), encoding='utf8')
    extension = root / 'custom.rs'
    extension.write_text('// handwritten extension')
    for filename in ('.env', 'secret.log', 'private.sqlite'):
        (root / filename).write_text('private-matrix-canary')
    with subprocess.Popen([ENGINE, 'mcp'], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, text=True, encoding='utf8') as builder:
        def rpc(method, params, notify=False):
            message = dict(jsonrpc='2.0', method=method, params=params)
            if not notify:
                message['id'] = 1
            print(json.dumps(message), file=builder.stdin, flush=True)
            if not notify:
                return json.loads(builder.stdout.readline())['result']

        def call(name, reject=False, **args):
            result = rpc('tools/call', dict(name=name, arguments=args))
            assert result['isError'] == reject, name
            if not reject:
                return json.loads(result['content'][0]['text'])

        rpc('initialize', dict(protocolVersion='2025-11-25'))
        rpc('notifications/initialized', {}, True)
        revision = call('preview_diff')['revision']
        call('generate_code', revision=revision)
        out = root / 'generated'
        first = digest(out)
        repeat = call('generate_code', revision=revision)
        assert not any(repeat[k] for k in ['added','changed','removed'])
        assert first == digest(out)
        # 模擬手動衝突及規格錯誤，分別核對拒絕後的完整輸出。
        edited = out / 'src/lib.rs'
        original = edited.read_bytes()
        edited.write_bytes(original + b'\n// manual change')
        conflict = digest(out)
        call('generate_code', reject=True, revision=revision)
        assert digest(out) == conflict
        edited.write_bytes(original)
        invalid = json.loads(source.read_text())
        invalid['entities'][0]['fields']['id'] = 'invalid_type'
        source.write_text(json.dumps(invalid))
        call('generate_code', reject=True, revision=revision)
        assert digest(out) == first and extension.read_text() == '// handwritten extension'
        source.write_text(json.dumps(spec))
        call('export_project')
        builder.stdin.close()
    exported = root / 'export'
    manifest = json.loads((out / '.manifest.json').read_text(encoding='utf8'))
    assert manifest['revision'] == revision and digest(exported) == manifest['files']
    assert all(b'private-matrix-canary' not in f.read_bytes()
               for f in exported.rglob('*') if f.is_file())
    return exported


def run(command, cwd):
    result = subprocess.run(command, cwd=cwd, check=True, capture_output=True, timeout=900)
    return result.stdout.decode('utf-8', 'replace')


def launch(directory, binary, role, probe):
    # 只傳遞執行所需設定，不把平台或模型憑證傳給成品。
    env = {k: os.environ[k] for k in ('SystemRoot', 'TEMP', 'TMP') if k in os.environ}
    env.update(BUSINESS_ENGINE_HOME=str(directory / 'home'), DEMO_HEADLESS='1',
               DEMO_ROLE=role, APP_ROLE=role)
    with subprocess.Popen([binary], cwd=directory, stderr=subprocess.PIPE, env=env, text=True) as app:
        try:
            url = app.stderr.readline().strip()
            assert url.startswith('http://127.0.0.1:')
            browser = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
            def request(path, body=None, expected=200, method=None):
                req = urllib.request.Request(url + path, headers={
                    'Origin':url, 'Content-Type':'application/json', 'X-Demo-Request':'1'},
                    data=json.dumps(body).encode() if body is not None else None,
                    method=method)
                try:
                    with browser.open(req, timeout=5) as response:
                        assert response.status == expected
                        return json.load(response) if path != '/' else response.read()
                except urllib.error.HTTPError as exc:
                    assert exc.code == expected
            assert request('/')
            probe(request)
        finally:
            app.terminate()


PAYMENT_ORDER = '10000000-0000-4000-8000-000000000000'


def payment_event(key, event, amount, outcome, time):
    return dict(order=PAYMENT_ORDER, amount=amount, time=time, key=key, event=event,
                currency='TWD', outcome=outcome)


def payments(call):
    assert call('/orders')['total'] == 1000
    call('/simulate', payment_event('simulate', 'simulate', 1200, 'success',
                                    '2026-01-31T15:59:00Z'))
    call('/refund', payment_event('refund', 'refund', 300, 'success',
                                  '2026-01-31T16:01:00Z'))
    report = call('/revenue?start=2026-01-31&end=2026-02-02')
    assert report['net'] == 900 and [row['net'] for row in report['days']] == [1200,-300]
    replay = call('/simulate', payment_event('simulate', 'simulate', 1200, 'success',
                                             '2026-01-31T15:59:00Z'))
    assert replay['duplicate'] is True and replay['state'] == 'success'
    report = call('/revenue?start=2026-01-31&end=2026-02-02')
    assert report['net'] == 900 and [row['net'] for row in report['days']] == [1200,-300]
    call('/simulate', payment_event('simulate', 'changed-amount', 1199, 'success',
                                    '2026-01-31T15:59:00Z'), expected=409)
    report = call('/revenue?start=2026-01-31&end=2026-02-02')
    assert report['net'] == 900 and [row['net'] for row in report['days']] == [1200,-300]
    call('/refund', payment_event('excess', 'excess', 901, 'success',
                                  '2026-01-31T16:01:00Z'), expected=409)
    report = call('/revenue?start=2026-01-31&end=2026-02-02')
    assert report['net'] == 900 and [row['net'] for row in report['days']] == [1200,-300]
    return [
        'payment-demo::http_manager_orders_all',
        'payment-demo::http_cross_month_report_900',
        'payment-demo::http_replay_not_double_credited',
        'payment-demo::http_same_key_different_content_rejected',
        'payment-demo::http_refund_excess_rejected',
    ]


def payment_denied(call):
    assert call('/orders')['total'] == 500
    call('/revenue?start=2026-01-31&end=2026-02-02', expected=403)
    return [
        'payment-demo::http_sales_orders_scoped',
        'payment-demo::http_sales_report_forbidden',
    ]


def inventory_http(call):
    item = '10000000-0000-4000-8000-000000000100'
    created_at = '2026-01-31T15:30:00Z'
    call('/entities/products', dict(id=item, sku='HTTP-1', name='Demo',
                                    stock=5, low_stock_threshold=4))
    call('/entities/stock_movements', dict(
        id='10000000-0000-4000-8000-000000000101', product_id=item,
        request_key='http-out', direction='out', quantity=2, created_at=created_at))
    assert call('/entities/products')['items'][0]['stock'] == 3
    assert call('/entities/stock_movements')['total'] == 1
    call('/entities/stock_movements', dict(
        id='10000000-0000-4000-8000-000000000102', product_id=item,
        request_key='http-out', direction='out', quantity=2, created_at=created_at), expected=409)
    assert call('/entities/products')['items'][0]['stock'] == 3
    assert call('/entities/stock_movements')['total'] == 1
    call(f'/entities/products/{item}', dict(stock=99), expected=403, method='PUT')
    assert call('/entities/products')['items'][0]['stock'] == 3
    return [
        'inventory::http_manager_create_and_deduct',
        'inventory::http_replay_rejected',
        'inventory::http_stock_update_rejected',
    ]


def inventory_viewer(call):
    call('/entities/stock_movements', dict(
        id='10000000-0000-4000-8000-000000000103',
        product_id='10000000-0000-4000-8000-000000000100',
        request_key='viewer-out', direction='out', quantity=1,
        created_at='2026-01-31T15:30:00Z'), expected=403)
    assert call('/entities/products')['items'][0]['stock'] == 3
    return ['inventory::http_viewer_movement_forbidden']


def inventory_mapped_http(call):
    item = '10000000-0000-4000-8000-000000000100'
    created_at = '2026-01-31T15:30:00Z'
    call('/entities/items', dict(id=item, sku='MAP-1', name='Demo',
                                 on_hand=5, reorder_level=4))
    call('/entities/item_ledger', dict(
        id='10000000-0000-4000-8000-000000000101', item_id=item,
        idempotency_key='http-out', flow='out', units=2, created_at=created_at))
    assert call('/entities/items')['items'][0]['on_hand'] == 3
    assert call('/entities/item_ledger')['total'] == 1
    call('/entities/item_ledger', dict(
        id='10000000-0000-4000-8000-000000000102', item_id=item,
        idempotency_key='http-out', flow='out', units=2, created_at=created_at),
        expected=409)
    assert call('/entities/items')['items'][0]['on_hand'] == 3
    assert call('/entities/item_ledger')['total'] == 1
    call(f'/entities/items/{item}', dict(on_hand=99), expected=403, method='PUT')
    assert call('/entities/items')['items'][0]['on_hand'] == 3
    return [
        'inventory_mapped::http_manager_create_and_deduct',
        'inventory_mapped::http_replay_rejected',
        'inventory_mapped::http_stock_update_rejected',
    ]


def inventory_mapped_viewer(call):
    call('/entities/item_ledger', dict(
        id='10000000-0000-4000-8000-000000000103',
        item_id='10000000-0000-4000-8000-000000000100',
        idempotency_key='viewer-out', flow='out', units=1,
        created_at='2026-01-31T15:30:00Z'), expected=403)
    assert call('/entities/items')['items'][0]['on_hand'] == 3
    return ['inventory_mapped::http_viewer_movement_forbidden']


HR_EMPLOYEE = '00000000-0000-0000-0000-000000000001'
HR_DEPARTMENT = '10000000-0000-4000-8000-000000000100'


def hr_http(call):
    call('/entities/departments', dict(id=HR_DEPARTMENT, code='D100', name='Dept'))
    call('/entities/employees', dict(
        id=HR_EMPLOYEE, department_id=HR_DEPARTMENT, employee_code='E1',
        name='Employee', title='Engineer', status='active',
        hired_at='2026-01-31T15:30:00Z'))
    listed = call('/entities/employees')
    assert listed['total'] == 1
    assert listed['items'][0]['title'] == 'Engineer'
    return ['hr::http_hr_create_employee_visible']


def hr_employee(call):
    listed = call('/entities/employees')
    assert listed['total'] == 1
    row = listed['items'][0]
    assert row['id'] == HR_EMPLOYEE
    assert 'title' not in row and 'left_at' not in row
    call('/entities/employees', dict(
        id='10000000-0000-4000-8000-000000000101',
        department_id=HR_DEPARTMENT, employee_code='E2', name='X', title='X',
        status='active', hired_at='2026-01-31T15:30:00Z'), expected=403)
    return [
        'hr::http_employee_self_view_without_restricted_fields',
        'hr::http_employee_create_forbidden',
    ]


def hr_terminate(call):
    call(f'/entities/employees/{HR_EMPLOYEE}',
         dict(status='terminated', left_at='2026-01-31T16:30:00Z'),
         expected=200, method='PUT')
    return ['hr::http_hr_terminate_employee']


def hr_former(call):
    call('/entities/employees', expected=403)
    return ['hr::http_terminated_employee_query_forbidden']


CRM_CUSTOMER = '10000000-0000-4000-8000-000000000100'


def crm_http(call):
    call('/entities/customers', dict(
        id=CRM_CUSTOMER, name='Alice', email='alice@example.invalid',
        phone='0912000001', status='active'))
    listed = call('/entities/customers')
    assert listed['total'] == 1
    row = listed['items'][0]
    assert row['email'] == 'a***@example.invalid'
    assert row.get('phone') is None
    searched = call('/entities/customers?q=alice%40example.invalid')
    assert searched['total'] == 0
    call(f'/entities/customers/{CRM_CUSTOMER}',
         dict(email='a***@example.invalid', name='Changed'),
         expected=400, method='PUT')
    after_reject = call('/entities/customers')['items'][0]
    assert after_reject['name'] == 'Alice'
    assert after_reject['email'] == 'a***@example.invalid'
    call('/reports/due?at=2026-01-31T16:30:00Z', expected=403)
    return [
        'crm::http_sales_create_and_masked_list',
        'crm::http_email_search_has_no_hit',
        'crm::http_masked_email_update_rejected',
        'crm::http_sales_report_forbidden',
    ]


def crm_report_reader(call):
    call('/entities/customers', dict(
        id='10000000-0000-4000-8000-000000000101',
        name='X', email='x@example.invalid', phone='000', status='active'),
        expected=403)
    return ['crm::http_report_reader_create_forbidden']


ERP_SUPPLIER = '10000000-0000-4000-8000-000000000100'
ERP_PRODUCT_A = '10000000-0000-4000-8000-000000000101'
ERP_PRODUCT_B = '10000000-0000-4000-8000-000000000102'
ERP_SALE_A = '10000000-0000-4000-8000-000000000111'
ERP_SALE_B = '10000000-0000-4000-8000-000000000112'
ERP_PURCHASE = '10000000-0000-4000-8000-000000000121'


def erp_http(call):
    call('/entities/suppliers', dict(id=ERP_SUPPLIER, code='SUP1', name='Supplier'))
    call('/entities/products', dict(id=ERP_PRODUCT_A, sku='P1', name='Item 1', stock=5))
    call('/entities/products', dict(id=ERP_PRODUCT_B, sku='P2', name='Item 2', stock=1))
    call('/entities/sales_orders', dict(
        id=ERP_SALE_A, product_id=ERP_PRODUCT_A, quantity=2,
        status='draft', request_key='http-s1'))
    call('/entities/sales_orders', dict(
        id=ERP_SALE_B, product_id=ERP_PRODUCT_B, quantity=2,
        status='draft', request_key='http-s2'))
    call('/entities/purchase_orders', dict(
        id=ERP_PURCHASE, supplier_id=ERP_SUPPLIER, product_id=ERP_PRODUCT_A,
        quantity=9, status='draft', request_key='http-po'))
    stocks = {row['id']: row['stock'] for row in call('/entities/products')['items']}
    assert stocks[ERP_PRODUCT_A] == 5 and stocks[ERP_PRODUCT_B] == 1
    call('/entities/sales_orders', dict(
        id='10000000-0000-4000-8000-000000000113', product_id=ERP_PRODUCT_A,
        quantity=1, status='confirmed', request_key='http-bad'), expected=400)
    call(f'/entities/purchase_orders/{ERP_PURCHASE}',
         dict(status='confirmed'), expected=400, method='PUT')
    stocks = {row['id']: row['stock'] for row in call('/entities/products')['items']}
    assert stocks[ERP_PRODUCT_A] == 5 and stocks[ERP_PRODUCT_B] == 1
    result = call('/sales/confirm', [ERP_SALE_A])
    assert result['confirmed'] == 1
    stocks = {row['id']: row['stock'] for row in call('/entities/products')['items']}
    assert stocks[ERP_PRODUCT_A] == 3 and stocks[ERP_PRODUCT_B] == 1
    orders = {row['id']: row['status'] for row in call('/entities/sales_orders')['items']}
    assert orders[ERP_SALE_A] == 'confirmed' and orders[ERP_SALE_B] == 'draft'
    call('/sales/confirm', [ERP_SALE_A], expected=409)
    stocks = {row['id']: row['stock'] for row in call('/entities/products')['items']}
    assert stocks[ERP_PRODUCT_A] == 3
    call('/sales/confirm', [ERP_SALE_B], expected=409)
    stocks = {row['id']: row['stock'] for row in call('/entities/products')['items']}
    assert stocks[ERP_PRODUCT_B] == 1
    orders = {row['id']: row['status'] for row in call('/entities/sales_orders')['items']}
    assert orders[ERP_SALE_B] == 'draft'
    return [
        'erp::http_drafts_do_not_change_stock',
        'erp::http_non_draft_create_rejected',
        'erp::http_purchase_cannot_self_approve',
        'erp::http_confirm_sales_deducts_stock',
        'erp::http_confirm_replay_rejected',
        'erp::http_insufficient_confirm_rolls_back',
    ]


BOOKING_RESOURCE = '10000000-0000-4000-8000-000000000100'
BOOKING_A = '10000000-0000-4000-8000-000000000111'
BOOKING_B = '10000000-0000-4000-8000-000000000112'
BOOKING_C = '10000000-0000-4000-8000-000000000113'
BOOKING_D = '10000000-0000-4000-8000-000000000114'


def booking_http(call):
    call('/entities/resources', dict(
        id=BOOKING_RESOURCE, code='R1', name='Room', duration_minutes=60))
    call('/entities/bookings', dict(
        id=BOOKING_A, resource_id=BOOKING_RESOURCE,
        start_at='2026-01-31T15:30:00Z', end_at='2026-01-31T16:30:00Z',
        status='booked'))
    call('/entities/bookings', dict(
        id=BOOKING_B, resource_id=BOOKING_RESOURCE,
        start_at='2026-01-31T16:30:00Z', end_at='2026-01-31T17:30:00Z',
        status='booked'))
    assert call('/entities/bookings')['total'] == 2
    call('/entities/bookings', dict(
        id=BOOKING_C, resource_id=BOOKING_RESOURCE,
        start_at='2026-01-31T16:00:00Z', end_at='2026-01-31T17:00:00Z',
        status='booked'), expected=409)
    assert call('/entities/bookings')['total'] == 2
    call(f'/entities/bookings/{BOOKING_B}', dict(status='cancelled'),
         expected=200, method='PUT')
    call('/entities/bookings', dict(
        id=BOOKING_D, resource_id=BOOKING_RESOURCE,
        start_at='2026-01-31T16:30:00Z', end_at='2026-01-31T17:30:00Z',
        status='booked'))
    bookings = {row['id']: row['status'] for row in call('/entities/bookings')['items']}
    assert len(bookings) == 3
    assert bookings[BOOKING_B] == 'cancelled' and bookings[BOOKING_D] == 'booked'
    call('/entities/bookings', dict(
        id='10000000-0000-4000-8000-000000000115',
        resource_id=BOOKING_RESOURCE,
        start_at='2026-01-31T16:30:00Z', end_at='2026-01-31T16:30:00Z',
        status='booked'), expected=400)
    assert call('/entities/bookings')['total'] == 3
    return [
        'booking::http_cross_day_slot_allowed',
        'booking::http_adjacent_slot_allowed',
        'booking::http_overlap_rejected',
        'booking::http_cancel_frees_slot',
        'booking::http_rebook_cancelled_slot',
        'booking::http_invalid_range_rejected',
    ]


def booking_customer(call):
    call('/entities/resources', dict(
        id='10000000-0000-4000-8000-000000000101',
        code='R2', name='Denied', duration_minutes=30), expected=403)
    call(f'/entities/bookings/{BOOKING_D}', expected=403, method='DELETE')
    return [
        'booking::http_customer_resource_create_forbidden',
        'booking::http_customer_delete_forbidden',
    ]


def matrix(name):
    spec = json.loads((ROOT / 'examples' / (name+'.json')).read_text(encoding='utf8'))
    engine_version = subprocess.check_output([ENGINE, '--version'], text=True).strip()
    sha = subprocess.check_output(['git','rev-parse','HEAD'], cwd=ROOT, text=True).strip()
    evidence = dict(template=name, spec=spec['spec_version'], sha=sha, engine=engine_version,
                    rustc=tool_version('rustc'), node=tool_version('node'), npm=tool_version(NPM),
                    system=platform.system(), arch=platform.machine(), result='failed')
    try:
        http_cases = []
        evidence['step'] = 'repeat-conflict-export'
        with tempfile.TemporaryDirectory() as isolated:
            out = Path(isolated) / 'app'
            with tempfile.TemporaryDirectory() as work:
                shutil.copytree(generate(Path(work),spec),out)
            evidence['step'] = 'standalone-build'
            run([NPM,'ci','--ignore-scripts','--no-audit'], out/'web')
            run([NPM,'run','build'], out/'web')
            run(['cargo','build','--locked','--target-dir','target'], out)
            binary = out / 'target/debug' / (spec['project'] + SUFFIX)
            evidence['step'] = 'standalone-http'
            role, endpoint = CASES[name]
            def probe(call):
                assert isinstance(call(endpoint)['orders' if name == 'payment-demo' else 'items'], list)
                if name == 'inventory':
                    http_cases.extend(inventory_http(call))
                elif name == 'inventory_mapped':
                    http_cases.extend(inventory_mapped_http(call))
                elif name == 'hr':
                    http_cases.extend(hr_http(call))
                elif name == 'crm':
                    http_cases.extend(crm_http(call))
                elif name == 'erp':
                    http_cases.extend(erp_http(call))
                elif name == 'booking':
                    http_cases.extend(booking_http(call))
                elif name == 'payment-demo':
                    http_cases.extend(payments(call))
            launch(out, binary, role, probe)
            evidence['step'] = 'business-and-denials'
            if name == 'payment-demo':
                launch(out, binary, 'sales', lambda call: http_cases.extend(payment_denied(call)))
                assert http_cases
                output = run(['cargo','test','--locked','--target-dir','target','--lib','--','checks::'], out)
                cases = sorted(
                    line[5:-7] for line in output.splitlines()
                    if line.startswith('test ') and line.endswith(' ... ok')
                )
                assert cases
                # 這兩個既有檢查在預設 payment-demo 規格下條件不成立而提前返回，
                # 沒有驗證任何行為；依 #61「缺項不可算成功」不列為通過案例。
                not_verified = [
                    'checks::approval',
                    'checks::advanced_scope_and_export',
                ]
                assert all(case in cases for case in not_verified)
                cases = [case for case in cases if case not in not_verified]
                assert cases
                evidence['cases'] = sorted(cases + http_cases)
                evidence['not_verified'] = sorted(not_verified)
            else:
                if name == 'inventory':
                    launch(out, binary, 'viewer', lambda call: http_cases.extend(inventory_viewer(call)))
                elif name == 'inventory_mapped':
                    launch(out, binary, 'viewer', lambda call: http_cases.extend(inventory_mapped_viewer(call)))
                elif name == 'hr':
                    launch(out, binary, 'employee', lambda call: http_cases.extend(hr_employee(call)))
                    launch(out, binary, 'hr', lambda call: http_cases.extend(hr_terminate(call)))
                    launch(out, binary, 'employee', lambda call: http_cases.extend(hr_former(call)))
                elif name == 'crm':
                    launch(out, binary, 'report_reader', lambda call: http_cases.extend(crm_report_reader(call)))
                elif name == 'booking':
                    launch(out, binary, 'customer', lambda call: http_cases.extend(booking_customer(call)))
                assert http_cases
                # 僅加入外部測試，成品本身維持與交付清單相同的服務程式。
                (out/'tests').mkdir(exist_ok=True)
                test = matrix_test_source(spec['project'])
                (out/'tests/matrix.rs').write_text(test, encoding='utf8')
                output = run(['cargo','test','--locked','--target-dir','target','--test','matrix','--',name+'::'],out)
                cases = sorted(
                    line[5:-7] for line in output.splitlines()
                    if line.startswith('test ') and line.endswith(' ... ok')
                )
                assert cases
                evidence['cases'] = sorted(cases + http_cases)
        evidence['result'] = 'passed'
    except Exception as exc:
        # 不輸出原始例外、API 回應或建置日誌，以免包含路徑、身分或其他敏感值。
        evidence['error'] = type(exc).__name__
        evidence['line'] = exc.__traceback__.tb_lineno
    print(json.dumps(evidence), flush=True)
    return evidence['result'] == 'passed'


if __name__ == '__main__':
    if sys.argv[1:] == ['--self-test']:
        self_test()
        sys.exit(0)
    names = sys.argv[1:] or list(CASES)
    if not __debug__ or not set(names) <= CASES.keys():
        sys.exit('expected an enabled assertion runtime and known template names')
    sys.exit(0 if all([matrix(name) for name in names]) else 1)
