# Текстуры окружения · инвентаризация 28 декабря 2026

Проверены 12 PNG в assets/surfaces и 91 GLB из src/client/models.rs. Все изображения декодированы. Совпадающие встроенные PNG объединены по SHA-256. В 95 ссылках материалов используется только baseColorTexture. Внешние поверхности используют base_color_texture и unlit. Исходники и UV не изменены.

26 оригиналов × 3 уровня износа = 78 готовых PNG. [Галерея выбора](texture-review/index.html). Группа 1 — выбран вариант 3. Группы 2–26 ожидают выбора. Подключение отложено, проверку в игре проводит владелец.

Для атласов указаны группы из models.rs и все файлы assets/models без расширения .glb. Последняя колонка содержит первые 12 символов SHA-256.

| № | PNG или группа | Размер | Каналы | Модели | SHA-256 |
|---|---|---|---|---|---|
| 1 | ceiling.png | 128×128 | RGB | — | da84fd88a0dc |
| 2 | floor_clean.png | 128×128 | RGB | — | 9772845df46e |
| 3 | floor_containment.png | 128×128 | RGB | — | a3031da60d2c |
| 4 | floor_corridor.png | 128×128 | RGB | — | fe56ebf27bea |
| 5 | floor_living.png | 128×128 | RGB | — | 69231b712cd4 |
| 6 | floor_main.png | 128×128 | RGB | — | f01fe0ee4298 |
| 7 | floor_technical.png | 128×128 | RGB | — | 029a88807d32 |
| 8 | wall_clean.png | 128×192 | RGB | — | 973017cfeeca |
| 9 | wall_containment.png | 128×192 | RGB | — | f5539c369a43 |
| 10 | wall_corridor.png | 128×192 | RGB | — | 82808178e8e0 |
| 11 | wall_living.png | 128×192 | RGB | — | f48f61876d95 |
| 12 | wall_technical.png | 128×192 | RGB | — | 420932d9c12e |
| 13 | wall_pipes | 512×512 | RGB | cei_duct, flo_cables, flo_drain, flo_grate, pip_alarm, pip_cables, pip_duct, pip_gauges, pip_radiator, pip_riser_a, pip_riser_b, pip_shelf, pip_valves | 785c90789b9c |
| 14 | room_details | 512×512 | RGBA | cei_fan, flo_papers, wal_coats, wal_darts, wal_eye_chart, wal_keys, wal_med_cabinet, wal_rules, wal_samples, wal_speaker, wal_tools, wal_tv, wal_whiteboard, wal_xray | 56c994dfddfc |
| 15 | doors | 512×512 | RGB | dor_exit, dor_room, dor_section, dor_toilet | 62caf15809c6 |
| 16 | signs | 256×256 | RGB | env_sign_barracks, env_sign_communications_room, env_sign_containment, env_sign_engineering, env_sign_generator_room, env_sign_main_exit, env_sign_main_laboratory, env_sign_main_laboratory_storage, env_sign_medical_office, env_sign_recreation_room, env_sign_security_room, env_sign_warehouse | d03512f13032 |
| 17 | fixtures | 512×512 | RGB | fix_extinguisher, fix_fuse_box, fix_hose, fix_lamp, fix_poster_a, fix_poster_b, fix_vent | a8af54fe9ce8 |
| 18 | furniture_b | 512×512 | RGBA | fur_barrels, fur_crate_island, fur_crates, fur_fume_hood, fur_gas, fur_lab_bench, fur_lab_island, fur_monitor_wall, fur_server, fur_tank, fur_workbench | 9b33d2cb19e5 |
| 19 | furniture_a | 512×512 | RGB | fur_bunk, fur_cabinet, fur_desk, fur_kitchen, fur_lockers, fur_med_bed, fur_mess_table, fur_sofa, fur_suit_rack, fur_vending | e3fe47027ad1 |
| 20 | generator_room | 512×512 | RGB | itm_fuel_canister, prp_electrical_panel, prp_generator | 94e7e294c0e4 |
| 21 | serum | 512×512 | RGB | itm_injector, prp_centrifuge, prp_injector_stand, prp_serum_rack | 6f1dcf7e4544 |
| 22 | sorting | 512×512 | RGB | itm_medicine_vial, prp_medicine_shelf, prp_sorting_bin, prp_sorting_table | b1c1b53682f0 |
| 23 | delivery | 256×256 | RGBA | itm_package, prp_drop_zone, prp_shelf_metal | 89695c44cba5 |
| 24 | laboratory | 512×512 | RGB | prp_analyzer, prp_lab_table | 3008c70e351a |
| 25 | week | 512×512 | RGB | prp_capsule, prp_mix_table, prp_radio_desk | 4e04ad9c423f |
| 26 | common | 512×512 | RGB | prp_crate_large | 118d0ec481cc |

## Границы и утверждённый план

Вне перечня — персонаж chr_employee, отдельный Lif.png без найденной ссылки в материалах окружения, генерируемые надписи и архивный файл Blender. Для Finish::Plain и Finish::Pipe без изображения сохранить назначенный цвет. Отдельной карты колонн не найдено. Проверить их фактическое покрытие в сцене.

1. По очереди обработать строки 1–26. Сохранить исходники, разместить новые PNG в assets/surfaces/variants и assets/models/variants по группам. Для каждого подготовить clean, light, moderate. На чистом сохранить конструктивные линии и тени, на втором добавить локальные следы касаний, на третьем оставить заметное старение на кромках без крупных пятен ржавчины. Сохранить пиксельные размеры, палитру, альфа-канал, раскладку островов и разметку знаков.
2. Проверить каждую тройку рядом с оригиналом, декодирование и отсутствие дублей. Для покрытий проверить мозаику 3×3 и стыки между вариантами. Для атласов проверить края UV-островов и уменьшенные уровни детализации.
3. В surface.rs и scene.rs выбирать вариант по стабильному ключу комнаты и связной поверхности без изменения UV. В models.rs и местах создания объектов расширить ключ кэша материала на уровень износа, выбирать один уровень на целый объект. Сохранить параметры материала, освещение и прозрачность. Не менять сетевой протокол.
4. Собрать клиент с --release --locked, проверить локально на loopback. Осмотреть вблизи и под углом все три состояния, стыки помещений, дверные рамы, колонны, трубы, мебель, вывески и оборудование при обычном и аварийном свете. Проверить повторную загрузку, журнал ошибок, время кадра и память. Зафиксировать покрытие каждой строки и снимки до и после.
