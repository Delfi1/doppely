# Текстуры окружения · инвентаризация 28 декабря 2026

Проверены 12 PNG в assets/surfaces и 91 GLB из src/client/models.rs. Все изображения декодированы. Совпадающие встроенные PNG объединены по SHA-256. В 95 ссылках материалов используется только baseColorTexture. Внешние поверхности используют base_color_texture и unlit. Исходники и UV не изменены.

Владелец принял визуальные изменения 28 декабря 2026 года. Из 78 подготовленных вариантов в проекте остались 25 выбранных PNG. Группа 17 использует исходный атлас. Каждой группе назначен один вариант, без случайного чередования. Исходные PNG и GLB сохранены.

Выбор (группа → вариант) — 1 → 3, 2 → 2, 3 → 3, 4 → 2, 5 → 2, 6 → 1, 7 → 3, 8 → 3, 9 → 2, 10 → 3, 11 → 3, 12 → 2, 13 → 3, 14 → 3, 15 → 2, 16 → 2, 17 → 0, 18 → 1, 19 → 1, 20 → 3, 21 → 1, 22 → 2, 23 → 3, 24 → 1, 25 → 3, 26 → 1.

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
