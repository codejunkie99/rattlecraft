# RattleCraft

[English](README.md) | فارسی

RattleCraft یک ویرایشگر تصویر لایه‌محور است که با زبان Rust نوشته شده است. این پروژه در قالب برنامه دسکتاپ، نسخه وب، ابزار خط فرمان و سرور مخصوص عامل‌های هوش مصنوعی (پروتکل MCP) ارائه می‌شود.

![پنجره اصلی RattleCraft](docs/window/main.png)

| | |
|---|---|
| ![سبک لایه](docs/window/layer-style.png) | ![Camera Raw](docs/window/camera-raw.png) |
| ![خط زمانی](docs/window/timeline.png) | ![سه‌بعدی](docs/window/scene3d.png) |

## امکانات

- **اسناد و لایه‌ها:** لایه، ماسک، Smart Object، لایه‌های تنظیم و جلوه‌های لایه؛ پشتیبانی از فضاهای رنگی RGB، CMYK، Lab و خاکستری با عمق ۸، ۱۶ و ۳۲ بیت.
- **قالب‌های فایل:** PSD، PSB، PNG، JPEG، TIFF، WebP، SVG، PDF و موارد دیگر. هنگام ویرایش فایل Photoshop، داده‌هایی که تغییر نکرده‌اند حفظ می‌شوند.
- **ابزارها:** ۵۴ ابزار برای نقاشی، انتخاب، روتوش، رسم شکل و نوشتن متن. قلم نوری از فشار و زاویه قلم پشتیبانی می‌کند.
- **فیلترها:** Camera Raw، Liquify، محوکردن، افزایش وضوح، شیدرها و افزونه‌ها.
- **حرکت و سه‌بعدی:** خط زمانی و فریم‌های کلیدی، خروجی ویدئو و GIF و لایه‌های سه‌بعدی با متریال و امکان نقاشی روی بافت.
- **رنگ و چاپ:** پروفایل‌های ICC، بررسی رنگ پیش از چاپ (Soft Proof) و چاپ.
- **خودکارسازی:** بیش از ۱۰۰۰ فرمان با پارامترهای JSON، امکان ضبط عملیات و اجرای دسته‌ای کارها.

بر اساس توضیحات پروژه، پردازش‌ها به‌صورت محلی روی رایانه انجام می‌شوند و برنامه فقط برای قابلیت چاپ از شبکه استفاده می‌کند.

## شروع کار

برای ساخت موتور و ابزار خط فرمان به Rust نسخهٔ 1.97 یا جدیدتر نیاز دارید.

### ابزار خط فرمان و سرور MCP

از ریشه مخزن اجرا کنید:

```bash
cargo build --release --locked --manifest-path rust-engine/Cargo.toml

rust-engine/target/release/rattlecraft-cli convert examples/sierra_dusk.psd out.png

rust-engine/target/release/rattlecraft-cli run examples/sierra_dusk.png filter.blur.gaussianBlur --params '{"radius": 4}' --out blur.png
```

برای مشاهدهٔ فرمان‌ها و گزینه‌ها:

```bash
rattlecraft-cli --help
```

راهنمای [CLI](docs/studio5/cli.md) و [MCP](docs/studio5/mcp.md) جزئیات بیشتری دارند.

### اجرای برنامه دسکتاپ

رابط دسکتاپ بر پایهٔ چارچوب [Rune](https://github.com/anomalyco/rune) ساخته شده و به Rust نسخهٔ 1.99.1 نیاز دارد. مخزن Rune باید با نام `rune-upstream` در کنار پوشهٔ این پروژه قرار بگیرد:

```bash
git clone https://github.com/anomalyco/rune.git ../rune-upstream
git -C ../rune-upstream checkout 22b484a2f18bfcabee83166f44f3e084381db019
cargo +1.99.1 run --release --manifest-path rune-app/Cargo.toml
```

برای ساخت بسته‌های نصب و قابل‌حمل در سیستم‌عامل‌های مختلف، راهنمای [بسته‌بندی](docs/PACKAGING.md) را ببینید. توضیحات نسخهٔ وب نیز در [راهنمای وب](docs/studio5/web.md) آمده است.

### دریافت نسخهٔ قابل‌حمل ویندوز

از بخش [Releases](https://github.com/imanbarati/rattlecraft/releases) می‌توانید بسته‌های منتشرشده را دریافت کنید. گردش‌کار انتشار ویندوز، بستهٔ ZIP برنامهٔ دسکتاپ و آرشیو ZIP ابزار خط فرمان را می‌سازد. پس از ادغام تغییرات در شاخهٔ `main)، گردش‌کار انتشار به‌صورت خودکار اجرا می‌شود؛ همچنین می‌توان آن را از بخش Actions به‌صورت دستی و با تعیین شماره نسخه اجرا کرد.

### اجرای آزمون‌ها

```bash
cargo test --locked --manifest-path rust-engine/Cargo.toml
cargo test --locked --workspace --manifest-path tools/ui-harness/Cargo.toml
```

فرمان دوم آزمون‌های رابط دسکتاپ را بدون اجرای Rune انجام می‌دهد. CI پروژه روی Linux، macOS و Windows اجرا می‌شود.

## مستندات

| سند | توضیحات |
|---|---|
| [بخش‌های موتور](docs/studio5/README.md) | ۲۵ بخش موتور، فرمان‌ها، قالب‌های فایل و محدودیت‌ها |
| [معماری](docs/ARCHITECTURE.md) | ساختار پوشه‌ها و اجزای پروژه |
| [بسته‌بندی](docs/PACKAGING.md) | ساخت بسته برای macOS، Windows و Linux |
| [برابری قابلیت‌ها](docs/PARITY.md) | مقایسه با PhotoCraft و موارد تکمیل‌نشده |
| [گزارش آزمون](docs/TEST_REPORT.md) | آزمون‌ها و نتایج آن‌ها |
| [معیار کارایی](docs/BENCHMARK.md) | سنجش سرعت موتور |
| [راستی‌آزمایی](docs/studio5/verification.md) | اثبات‌های ریاضی مربوط به فرمول‌های موتور |

## محدودیت‌ها

- آزمون‌های رابط در محیط بدون نمایشگر اجرا می‌شوند؛ استفاده از این نسخه با قلم نوری واقعی یا چاپگر واقعی به‌طور کامل بررسی نشده است.
- چاپ مستقیم در Windows کار نمی‌کند؛ در این سیستم‌عامل می‌توانید خروجی PDF ذخیره کنید.
- اثبات‌ها فقط فرمول‌ها را پوشش می‌دهند و درستی کل برنامه را اثبات نمی‌کنند.
- برخی قابلیت‌ها هنوز کامل نیستند. جزئیات هر مورد در [PARITY.md](docs/PARITY.md) آمده است.

## مجوز

این پروژه تحت مجوز Apache-2.0 منتشر شده است. فایل [ATTRIBUTION.md](ATTRIBUTION.md) فونت‌ها، آیکون‌ها، مشخصات و پروژه‌های مورد استفاده را معرفی می‌کند. قابلیت‌ها و نام فرمان‌ها از پروژهٔ [PhotoCraft](https://github.com/storytold/photocraft) الهام گرفته‌اند.
