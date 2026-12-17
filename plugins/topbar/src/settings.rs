//! topbar: settings (split out of main.rs; shares its items through `super::*`).
use super::*;

/// The gear's menu: one short page in plain words, each row showing its current value on the right. A row with "›" opens
/// a small page of choices; picking there keeps the page open, so choices can be tried in a row.
pub(crate) unsafe fn style_menu() {
    use i18n::style as st;
    let items = vec![
        fly::MItem::head(t!("Внешний вид", "Look", ja: "外観", pt: "Aparência", zh: "外观")),
        fly::MItem::new(t!("Тема", "Theme", ja: "テーマ", pt: "Tema", zh: "主题")).hint(style_name(style())).swatch(i18n::style::pal().accent),
        fly::MItem::new(t!("Цвета и прозрачность", "Colors and transparency", ja: "色と透明度", pt: "Cores e transparência", zh: "颜色与透明度")).hint("›"),
        fly::MItem::new(t!("Сохранённые виды", "Saved looks", ja: "保存した外観", pt: "Aparências salvas", zh: "已保存的外观")).hint("›"),
        fly::MItem::new(t!("Язык", "Language", ja: "言語", pt: "Idioma", zh: "语言")).hint(i18n::lang().name()),
        fly::MItem::new(t!("Горячие клавиши", "Keyboard shortcuts", ja: "キーボード ショートカット", pt: "Atalhos de teclado", zh: "快捷键")).hint("›"),
        fly::MItem::head(t!("Панель", "Bar", ja: "バー", pt: "Barra", zh: "任务栏")).sep(),
        fly::MItem::new(t!("Где панель", "Where the bar is", ja: "バーの位置", pt: "Onde fica a barra", zh: "任务栏位置")).hint(side_name(st::side())),
        fly::MItem::new(t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小")).hint(format!("{} · {} %", size_name(st::bar_size()), st::icon_size())),
        fly::MItem::new(t!("Кнопки на панели", "Buttons on the bar", ja: "バーのボタン", pt: "Botões na barra", zh: "任务栏按钮")).hint(if st::align_left() { t!("слева", "left", ja: "左", pt: "à esquerda", zh: "靠左") } else { t!("по центру", "centered", ja: "中央", pt: "no centro", zh: "居中") }),
        fly::MItem::new(t!("Прятать панель, пока она не нужна", "Hide the bar until needed", ja: "必要なときだけバーを表示", pt: "Esconder a barra até ser necessária", zh: "不用时隐藏任务栏")).on(st::autohide()),
        fly::MItem::new(t!("Окна и мониторы", "Windows and monitors", ja: "ウィンドウとモニター", pt: "Janelas e monitores", zh: "窗口与显示器")).hint("›"),
        fly::MItem::new(t!("Сбросить всё по умолчанию…", "Reset everything to defaults…", ja: "すべて初期設定に戻す…", pt: "Restaurar tudo ao padrão…", zh: "将所有设置恢复默认…")).danger().sep(),
    ];
    gear_page("\u{E713}", t!("Настройки панели", "Bar settings", ja: "バーの設定", pt: "Configurações da barra", zh: "任务栏设置"), t!("Вид панели и программ WinRust", "Look of the bar and the WinRust programs", ja: "バーと WinRust プログラムの外観", pt: "Aparência da barra e dos programas da WinRust", zh: "任务栏与 WinRust 程序的外观"), items, |i| match i {
        1 => theme_page(),
        2 => colors_page(),
        3 => templates_page(),
        4 => language_page(),
        5 => {
            if !i18n::shortcuts::open_tool(None) {
                gear_page("\u{E765}", t!("Горячие клавиши", "Keyboard shortcuts", ja: "キーボード ショートカット", pt: "Atalhos de teclado", zh: "快捷键"), t!("Сначала установите rust-shortcuts", "Install rust-shortcuts first", ja: "先に rust-shortcuts をインストールしてください", pt: "Instale o rust-shortcuts primeiro", zh: "请先安装 rust-shortcuts"), vec![back()], |_| style_menu());
            }
        }
        7 => side_page(),
        8 => size_page(),
        9 => buttons_page(),
        10 => {
            st::set_autohide(!st::autohide()); // the reserved strip comes or goes with it
            relook(true);
            style_menu();
        }
        11 => windows_page(),
        12 => reset_page(),
        _ => {}
    });
}

/// One page of the gear's menu, opened at the gear.
pub(crate) unsafe fn gear_page(glyph: &'static str, title: &str, sub: &str, items: Vec<fly::MItem>, pick: impl FnOnce(usize) + 'static) {
    let bar = BAR.load(Relaxed) as HWND;
    fly::menu(tip_cx(&bar_layout(bar), GEAR), Some((null_mut(), glyph, title.to_string(), sub.to_string())), items, pick);
}

pub(crate) fn back() -> fly::MItem {
    fly::MItem::new(t!("‹   Назад", "‹   Back", ja: "‹   戻る", pt: "‹   Voltar", zh: "‹   返回"))
}

pub(crate) fn style_name(s: i18n::style::Style) -> &'static str {
    use i18n::style::Style::*;
    match s {
        Normal => t!("Обычный", "Normal", ja: "通常", pt: "Normal", zh: "正常"),
        Terminal => t!("Терминал", "Terminal", ja: "ターミナル", pt: "Terminal", zh: "终端"),
        Dock => t!("Плавающий док", "Floating dock", ja: "フローティング ドック", pt: "Dock flutuante", zh: "悬浮停靠"),
        Tiling => t!("Тайлинг", "Tiling", ja: "タイル表示", pt: "Lado a lado", zh: "平铺"),
        Road => t!("Белая дорога", "White road", ja: "白い道", pt: "Estrada branca", zh: "白色道路"),
        Ruby => t!("Рубин", "Ruby", ja: "ルビー", pt: "Rubi", zh: "红宝石"),
        Win98 => "Windows 98",
        Win7 => "Windows 7",
    }
}

/// Repaints the bar in the new look; `moved` = its place or size may have changed too.
pub(crate) unsafe fn relook(moved: bool) {
    let bar = BAR.load(Relaxed) as HWND;
    place(bar);
    if moved {
        bar_anim(bar);
    }
    apply_opacity(bar);
    InvalidateRect(bar, null(), 0);
}

/// The language of every WinRust program (written to lang.txt; the others pick it up when they start).
pub(crate) unsafe fn language_page() {
    use i18n::Lang::*;
    let mut items = vec![back()];
    for (k, l) in [En, Ru, Ja, Pt, Zh].into_iter().enumerate() {
        let it = fly::MItem::new(l.name()).on(l == i18n::lang());
        items.push(if k == 0 { it.sep() } else { it });
    }
    gear_page("\u{E774}", t!("Язык", "Language", ja: "言語", pt: "Idioma", zh: "语言"), t!("Язык всех программ WinRust", "The language of every WinRust program", ja: "すべての WinRust プログラムの言語", pt: "O idioma de todos os programas da WinRust", zh: "所有 WinRust 程序的语言"), items, move |i| {
        let Some(&l) = i.checked_sub(1).and_then(|k| [En, Ru, Ja, Pt, Zh].get(k)) else { return style_menu() };
        i18n::set_lang(l);
        InvalidateRect(BAR.load(Relaxed) as HWND, null(), 0);
        language_page();
    });
}

pub(crate) unsafe fn theme_page() {
    let mut items = vec![back()];
    for (k, &s) in i18n::style::ALL.iter().enumerate() {
        let it = fly::MItem::new(style_name(s)).swatch(i18n::style::PALS[k].accent).on(s == style()).beta(s.beta());
        items.push(if k == 0 { it.sep() } else { it });
    }
    gear_page("\u{E790}", t!("Тема", "Theme", ja: "テーマ", pt: "Tema", zh: "主题"), t!("Готовый вид панели и окон", "A ready-made look for the bar and windows", ja: "バーとウィンドウのできあいの外観", pt: "Uma aparência pronta para a barra e as janelas", zh: "任务栏和窗口的现成外观"), items, |i| {
        let Some(&s) = i.checked_sub(1).and_then(|k| i18n::style::ALL.get(k)) else { return style_menu() };
        i18n::style::set_style(s);
        relook(false);
        theme_page();
    });
}

pub(crate) fn side_name(s: i18n::style::Side) -> &'static str {
    use i18n::style::Side::*;
    match s {
        Bottom => t!("Снизу", "Bottom", ja: "下", pt: "Embaixo", zh: "底部"),
        Top => t!("Сверху", "Top", ja: "上", pt: "Em cima", zh: "顶部"),
        Left => t!("Слева", "Left", ja: "左", pt: "Esquerda", zh: "左侧"),
        Right => t!("Справа", "Right", ja: "右", pt: "Direita", zh: "右侧"),
    }
}

pub(crate) fn size_name(n: u8) -> &'static str {
    match n {
        0 => t!("Маленькая", "Small", ja: "小", pt: "Pequena", zh: "小"),
        2 => t!("Большая", "Large", ja: "大", pt: "Grande", zh: "大"),
        _ => t!("Обычная", "Normal", ja: "通常", pt: "Normal", zh: "正常"),
    }
}

/// Which edge of the screen the bar sits on.
pub(crate) unsafe fn side_page() {
    use i18n::style::{self as st, Side};
    const SIDES: [Side; 4] = [Side::Bottom, Side::Top, Side::Left, Side::Right];
    let mut items = vec![back()];
    for (k, &s) in SIDES.iter().enumerate() {
        let it = fly::MItem::new(side_name(s)).on(st::side() == s);
        items.push(if k == 0 { it.sep() } else { it });
    }
    gear_page("\u{E8A1}", t!("Где панель", "Where the bar is", ja: "バーの位置", pt: "Onde fica a barra", zh: "任务栏位置"), t!("У какого края экрана", "Which edge of the screen", ja: "画面のどの端に置くか", pt: "Em qual borda da tela", zh: "位于屏幕哪一边"), items, |i| {
        let Some(&s) = i.checked_sub(1).and_then(|k| SIDES.get(k)) else { return style_menu() };
        st::set_side(s);
        relook(true);
        side_page();
    });
}

/// The bar's thickness and the size of the icons on it, on one page.
pub(crate) unsafe fn size_page() {
    use i18n::style as st;
    const ICONS: [u8; 6] = [50, 60, 70, 80, 90, 100];
    let mut items = vec![back(), fly::MItem::head(t!("Панель", "Bar", ja: "バー", pt: "Barra", zh: "任务栏")).sep()];
    items.extend((0..3u8).map(|n| fly::MItem::new(size_name(n)).on(st::bar_size() == n)));
    items.push(fly::MItem::head(t!("Значки", "Icons", ja: "アイコン", pt: "Ícones", zh: "图标")));
    items.extend(ICONS.iter().map(|&v| fly::MItem::new(format!("{v} %")).on(st::icon_size() == v)));
    gear_page("\u{E740}", t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小"), t!("Толщина панели и размер значков", "How thick the bar is and how big its icons are", ja: "バーの太さとアイコンの大きさ", pt: "Espessura da barra e tamanho dos ícones", zh: "任务栏粗细与图标大小"), items, |i| {
        match i {
            2..=4 => {
                st::set_bar_size((i - 2) as u8);
                relook(true);
            }
            _ => {
                let Some(&v) = i.checked_sub(6).and_then(|k| ICONS.get(k)) else { return style_menu() };
                st::set_icon_size(v);
                reload_icons();
                relook(false);
            }
        }
        size_page();
    });
}

/// Where the buttons sit and which extra buttons the bar shows.
pub(crate) unsafe fn buttons_page() {
    use i18n::style as st;
    let items = vec![
        back(),
        fly::MItem::head(t!("Кнопки программ", "App buttons", ja: "アプリのボタン", pt: "Botões dos aplicativos", zh: "应用按钮")).sep(),
        fly::MItem::new(t!("По центру, как в Windows 11", "Centered, like Windows 11", ja: "中央 (Windows 11 風)", pt: "No centro, como no Windows 11", zh: "居中，如同 Windows 11")).on(!st::align_left()),
        fly::MItem::new(t!("Слева, как в Windows 10", "On the left, like Windows 10", ja: "左 (Windows 10 風)", pt: "À esquerda, como no Windows 10", zh: "靠左，如同 Windows 10")).on(st::align_left()),
        fly::MItem::head(t!("Кнопка Пуск", "Start button", ja: "スタート ボタン", pt: "Botão Iniciar", zh: "开始按钮")),
        fly::MItem::new(t!("Вместе с кнопками программ", "With the app buttons", ja: "アプリのボタンと一緒", pt: "Junto com os botões dos aplicativos", zh: "与应用按钮在一起")).on(!st::start_left()),
        fly::MItem::new(t!("Отдельно, в самом углу", "On its own, in the corner", ja: "単独で隅に配置", pt: "Sozinho, no canto", zh: "单独放在角落")).on(st::start_left()),
        fly::MItem::head(t!("Ещё", "Extra", ja: "その他", pt: "Extras", zh: "其他")),
        fly::MItem::new(t!("Кнопки перезагрузки и выключения", "Restart and shut down buttons", ja: "再起動とシャットダウンのボタン", pt: "Botões de reiniciar e desligar", zh: "重启和关机按钮")).on(crate::power_shown()),
    ];
    gear_page("\u{E8A9}", t!("Кнопки на панели", "Buttons on the bar", ja: "バーのボタン", pt: "Botões na barra", zh: "任务栏按钮"), t!("Где они стоят и какие видны", "Where they sit and which are shown", ja: "ボタンの位置と表示するもの", pt: "Onde ficam e quais aparecem", zh: "按钮的位置以及显示哪些"), items, |i| {
        match i {
            2 | 3 => st::set_align_left(i == 3),
            5 | 6 => st::set_start_left(i == 6),
            8 => crate::set_power_shown(!crate::power_shown()),
            _ => return style_menu(),
        }
        relook(true);
        buttons_page();
    });
}

/// How windows behave and where the bar shows up on several monitors.
pub(crate) unsafe fn windows_page() {
    use i18n::style as st;
    let items = vec![
        back(),
        fly::MItem::head(t!("Окна", "Windows", ja: "ウィンドウ", pt: "Janelas", zh: "窗口")).sep(),
        fly::MItem::new(t!("Прилипают к краям экрана и друг к другу", "Snap to screen edges and to each other", ja: "画面の端やほかのウィンドウに吸着", pt: "Grudam nas bordas da tela e umas nas outras", zh: "吸附到屏幕边缘和其他窗口")).on(crate::stick()),
        fly::MItem::new(t!("Разложить открытые окна плиткой", "Tile the open windows", ja: "開いているウィンドウを並べて表示", pt: "Organizar as janelas abertas lado a lado", zh: "平铺打开的窗口")).hint(i18n::shortcuts::get(i18n::shortcuts::Action::BarTile).display()),
        fly::MItem::head(t!("Несколько мониторов", "Several monitors", ja: "複数のモニター", pt: "Vários monitores", zh: "多显示器")),
        fly::MItem::new(t!("Панель на каждом мониторе", "A bar on every monitor", ja: "すべてのモニターにバー", pt: "Uma barra em cada monitor", zh: "每个显示器都有任务栏")).on(second::enabled()),
        fly::MItem::new(t!("Alt+Tab показывает окна только своего монитора", "Alt+Tab shows only the windows of its monitor", ja: "Alt+Tab はそのモニターのウィンドウだけを表示", pt: "Alt+Tab mostra só as janelas do próprio monitor", zh: "Alt+Tab 只显示本显示器上的窗口")).on(st::alttab_per_monitor()),
    ];
    gear_page("\u{E7F4}", t!("Окна и мониторы", "Windows and monitors", ja: "ウィンドウとモニター", pt: "Janelas e monitores", zh: "窗口与显示器"), t!("Как ведут себя окна", "How windows behave", ja: "ウィンドウの動作", pt: "Como as janelas se comportam", zh: "窗口的行为"), items, |i| {
        match i {
            2 => crate::set_stick(!crate::stick()),
            3 => return tile_windows(), // an action: the menu closes so the windows can be seen
            5 => {
                second::set_enabled(!second::enabled());
                relook(true);
            }
            6 => st::set_alttab_per_monitor(!st::alttab_per_monitor()),
            _ => return style_menu(),
        }
        windows_page();
    });
}

/// Bar transparency from the colours page (the window is layered; 100 % = opaque).
pub(crate) unsafe fn apply_opacity(hwnd: HWND) {
    SetLayeredWindowAttributes(hwnd, 0, (255 * i18n::style::bar_opacity() as u32 / 100) as u8, LWA_ALPHA);
}

/// The user's own look: every colour of the bar and the WinRust windows, and the bar's transparency. Each colour opens
/// the Windows colour dialog; the last row goes back to the chosen theme's colours.
pub(crate) unsafe fn colors_page() {
    use windows_sys::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
    const PCT: [u8; 5] = [100, 85, 70, 55, 40];
    let colors = [
        t!("Фон", "Background", ja: "背景", pt: "Fundo", zh: "背景"),
        t!("Линии и рамки", "Lines and borders", ja: "線と枠", pt: "Linhas e bordas", zh: "线条与边框"),
        t!("Наведение", "Hover", ja: "ホバー", pt: "Passar o mouse", zh: "悬停"),
        t!("Нажатие и выбранное", "Pressed and selected", ja: "押下中と選択中", pt: "Pressionado e selecionado", zh: "按下和选中"),
        t!("Акцент", "Accent", ja: "アクセント", pt: "Destaque", zh: "强调色"),
        t!("Текст", "Text", ja: "テキスト", pt: "Texto", zh: "文本"),
        t!("Второстепенный текст", "Secondary text", ja: "補助テキスト", pt: "Texto secundário", zh: "次要文本"),
    ];
    let cur = i18n::style::custom_colors().unwrap_or([u32::MAX; 7]);
    let p = i18n::style::pal();
    let now = [p.bg, p.line, p.hover, p.active, p.accent, p.text, p.dim]; // what is shown now: the dialog starts there
    let mut items = vec![back(), fly::MItem::head(t!("Цвета (точка справа: изменён вами)", "Colors (dot on the right: changed by you)", ja: "色 (右の点: 変更済み)", pt: "Cores (ponto à direita: alterada por você)", zh: "颜色（右侧圆点：已由你更改）")).sep()];
    items.extend(colors.iter().enumerate().map(|(i, n)| fly::MItem::new(*n).swatch(now[i]).on(cur[i] != u32::MAX)));
    items.push(fly::MItem::head(t!("Непрозрачность панели", "Bar opacity", ja: "バーの不透明度", pt: "Opacidade da barra", zh: "任务栏不透明度")));
    items.extend(PCT.iter().map(|&v| fly::MItem::new(if v == 100 { t!("100 %, без прозрачности", "100 %, solid", ja: "100 %、不透明", pt: "100 %, sólida", zh: "100 %，不透明").to_string() } else { format!("{v} %") }).on(i18n::style::bar_opacity() == v)));
    items.push(fly::MItem::new(t!("Вернуть цвета темы", "Back to the theme's colors", ja: "テーマの色に戻す", pt: "Voltar às cores do tema", zh: "恢复主题颜色")).danger().sep());
    let (c0, o0) = (2, 3 + colors.len()); // first colour row, first opacity row
    gear_page("\u{E790}", t!("Цвета и прозрачность", "Colors and transparency", ja: "色と透明度", pt: "Cores e transparência", zh: "颜色与透明度"), t!("Поверх выбранной темы", "On top of the chosen theme", ja: "選択したテーマの上に適用", pt: "Sobre o tema escolhido", zh: "在所选主题之上"), items, move |i| {
        let bar = BAR.load(Relaxed) as HWND;
        if i == 0 {
            return style_menu();
        } else if (c0..c0 + colors.len()).contains(&i) {
            static CUST: std::sync::Mutex<[u32; 16]> = std::sync::Mutex::new([0xFFFFFF; 16]);
            let mut cust = CUST.lock().unwrap();
            let mut cc: CHOOSECOLORW = zeroed();
            cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
            cc.hwndOwner = bar;
            cc.rgbResult = now[i - c0];
            cc.lpCustColors = cust.as_mut_ptr();
            cc.Flags = CC_RGBINIT | CC_FULLOPEN;
            if ChooseColorW(&mut cc) != 0 {
                i18n::style::set_custom_color(i - c0, Some(cc.rgbResult));
            }
        } else if let Some(&v) = i.checked_sub(o0).and_then(|k| PCT.get(k)) {
            i18n::style::set_bar_opacity(v);
        } else {
            i18n::style::reset_custom();
        }
        apply_opacity(bar);
        InvalidateRect(bar, null(), 0);
        colors_page();
    });
}

/// Saved looks (theme + colours + opacity): apply one, save what is on screen, delete.
pub(crate) unsafe fn templates_page() {
    use i18n::style::{ALL, PALS, Theme};
    let list = i18n::style::themes();
    let now = Theme::current("");
    let mut items = vec![back(), fly::MItem::head(t!("Мои виды", "My looks", ja: "マイ外観", pt: "Minhas aparências", zh: "我的外观")).sep()];
    if list.is_empty() {
        items.push(fly::MItem::head(t!("Пока пусто: настройте вид и сохраните", "None yet: set up a look and save it", ja: "まだありません: 外観を設定して保存してください", pt: "Nenhum ainda: monte uma aparência e salve", zh: "暂无：设置好外观后保存")));
    }
    let first = items.len(); // index of the first template row
    for th in &list {
        let accent = if th.colors[4] != u32::MAX { th.colors[4] } else { PALS[ALL.iter().position(|&s| s == th.style).unwrap_or(0)].accent };
        let same = (th.style, th.colors, th.opacity) == (now.style, now.colors, now.opacity);
        items.push(fly::MItem::new(th.name.clone()).hint(style_name(th.style)).swatch(accent).on(same));
    }
    let save = items.len();
    items.push(fly::MItem::new(t!("Запомнить то, что сейчас на экране", "Save what is on screen now", ja: "今の外観を保存", pt: "Salvar o que está na tela agora", zh: "保存当前外观")).sep());
    if !list.is_empty() {
        items.push(fly::MItem::new(t!("Удалить шаблон…", "Delete a template…", ja: "テンプレートを削除…", pt: "Excluir um modelo…", zh: "删除模板…")).danger());
    }
    gear_page("\u{E8F1}", t!("Сохранённые виды", "Saved looks", ja: "保存した外観", pt: "Aparências salvas", zh: "已保存的外观"), t!("Свои наборы на любое настроение", "Your own looks for any mood", ja: "気分に合わせたオリジナルの外観", pt: "Suas próprias aparências para qualquer humor", zh: "随心保存自己的外观"), items, move |i| {
        let mut list = list;
        if i == 0 {
            return style_menu();
        } else if (first..save).contains(&i) {
            list[i - first].apply();
            relook(false);
        } else if i == save {
            let name = |n: usize| tf!("Шаблон {}", "Template {}", ja: "テンプレート {}", pt: "Modelo {}", zh: "模板 {}", n);
            let n = (1..).find(|&n| !list.iter().any(|t| t.name == name(n))).unwrap_or(1);
            list.push(Theme::current(&name(n)));
            i18n::style::save_themes(&list);
        } else {
            return delete_page();
        }
        templates_page();
    });
}

pub(crate) unsafe fn delete_page() {
    let list = i18n::style::themes();
    let mut items = vec![back()];
    for (k, th) in list.iter().enumerate() {
        let it = fly::MItem::new(th.name.clone()).hint(style_name(th.style)).danger();
        items.push(if k == 0 { it.sep() } else { it });
    }
    gear_page("\u{E74D}", t!("Удалить шаблон", "Delete a template", ja: "テンプレートを削除", pt: "Excluir um modelo", zh: "删除模板"), t!("Нажмите на шаблон, чтобы удалить", "Click a template to delete it", ja: "削除するテンプレートをクリック", pt: "Clique em um modelo para excluí-lo", zh: "点击模板即可删除"), items, move |i| {
        let mut list = list;
        if i == 0 || i > list.len() {
            return templates_page();
        }
        list.remove(i - 1);
        i18n::style::save_themes(&list);
        if list.is_empty() { templates_page() } else { delete_page() }
    });
}

pub(crate) unsafe fn reset_page() {
    let items = vec![fly::MItem::new(t!("Да, сбросить", "Yes, reset", ja: "はい、リセットします", pt: "Sim, restaurar", zh: "是，重置")).danger(), fly::MItem::new(t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消"))];
    gear_page("\u{E777}", t!("Сбросить всё?", "Reset everything?", ja: "すべてをリセットしますか?", pt: "Restaurar tudo?", zh: "全部重置？"), t!("Тема, цвета, панель. Сохранённые виды останутся", "Theme, colors, bar. Saved looks stay", ja: "テーマ、色、バー。保存した外観は残ります", pt: "Tema, cores, barra. As aparências salvas permanecem", zh: "主题、颜色、任务栏。已保存的外观保留"), items, |i| {
        if i == 0 {
            i18n::style::reset_all();
            relook(true);
        }
        style_menu();
    });
}
