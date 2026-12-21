use std::{fs, path::Path};

use super::*;
use crate::stack::{self, tests::project};

fn create(root: &Path, kind: Kind, dir: &str, name: &str) -> Vec<String> {
    let stack = stack::detect(root);
    let plan = plan(&stack, kind, &root.join(dir), name).unwrap();
    apply(&plan).unwrap();
    plan.create
        .iter()
        .map(|(p, _)| crate::platform::slashed(p.strip_prefix(root).unwrap()))
        .collect()
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap()
}

#[test]
fn names_are_understood_however_they_are_typed() {
    for text in [
        "user-profile",
        "UserProfile",
        "userProfile",
        "user_profile",
        "user profile",
    ] {
        assert_eq!(Name::new(text).pascal(), "UserProfile", "{text}");
        assert_eq!(Name::new(text).kebab(), "user-profile");
    }
    assert_eq!(Name::new("HTTPClient").kebab(), "http-client");
    assert_eq!(Name::new("UserService").without("service").pascal(), "User");
    assert_eq!(Name::new("service").without("service").pascal(), "Service");
}

#[test]
fn an_angular_component_follows_the_workspace_settings_and_its_neighbours() {
    let (_dir, root) = project(&[
        (
            "package.json",
            r#"{"dependencies":{"@angular/core":"^19.2.0"}}"#,
        ),
        (
            "angular.json",
            r#"{"projects":{"shop":{"root":"","prefix":"shop","schematics":{"@schematics/angular:component":{"style":"scss"}}}}}"#,
        ),
        (
            "src/app/home/home.component.ts",
            "@Component({ selector: 'shop-home', templateUrl: './home.component.html', styleUrl: './home.component.scss', changeDetection: ChangeDetectionStrategy.OnPush })\nexport class HomeComponent {}",
        ),
        (
            "src/app/home/home.component.spec.ts",
            "describe('x', () => {});",
        ),
    ]);
    let files = create(&root, Kind::AngularComponent, "src/app", "shared/UserCard");
    assert_eq!(
        files,
        [
            "src/app/shared/user-card/user-card.component.ts",
            "src/app/shared/user-card/user-card.component.html",
            "src/app/shared/user-card/user-card.component.scss",
            "src/app/shared/user-card/user-card.component.spec.ts",
        ]
    );
    let source = read(&root, &files[0]);
    assert!(source.contains("selector: 'shop-user-card',"));
    assert!(source.contains("export class UserCardComponent {}"));
    assert!(source.contains("ChangeDetectionStrategy.OnPush"));
    assert!(source.contains("styleUrl: './user-card.component.scss'"));
    // Version 19 : autonome par défaut, les voisins ne l'écrivent pas.
    assert!(!source.contains("standalone"));
    // Le même nom une seconde fois est refusé.
    let stack = stack::detect(&root);
    let again = plan(
        &stack,
        Kind::AngularComponent,
        &root.join("src/app/shared"),
        "user-card",
    );
    assert!(again.unwrap_err().contains("existe déjà"));
}

#[test]
fn a_recent_angular_project_drops_the_suffixes_and_an_old_one_declares_in_its_module() {
    let (_dir, root) = project(&[(
        "package.json",
        r#"{"dependencies":{"@angular/core":"~20.1.0"}}"#,
    )]);
    let files = create(&root, Kind::AngularComponent, "src", "badge");
    assert_eq!(files[0], "src/badge/badge.ts");
    assert!(read(&root, &files[0]).contains("export class Badge {}"));
    let files = create(&root, Kind::AngularService, "src", "cart");
    assert_eq!(files, ["src/cart.ts", "src/cart.spec.ts"]);

    let (_dir, root) = project(&[
        (
            "package.json",
            r#"{"dependencies":{"@angular/core":"16.0.0"}}"#,
        ),
        (
            "src/app/app.module.ts",
            "import { NgModule } from '@angular/core';\nimport { OldComponent } from './old/old.component';\n\n@NgModule({\n  declarations: [OldComponent],\n})\nexport class AppModule {}\n",
        ),
        (
            "src/app/old/old.component.ts",
            "@Component({ selector: 'app-old', templateUrl: './old.component.html', styleUrls: ['./old.component.css'] })\nexport class OldComponent {}",
        ),
    ]);
    create(&root, Kind::AngularComponent, "src/app", "news");
    let module = read(&root, "src/app/app.module.ts");
    assert!(
        module.contains("declarations: [NewsComponent, OldComponent]"),
        "{module}"
    );
    assert!(module.contains("import { NewsComponent } from './news/news.component';\n\n@NgModule"));
}

#[test]
fn a_react_component_copies_its_neighbours() {
    let (_dir, root) = project(&[
        (
            "package.json",
            r#"{"dependencies":{"react":"19"},"devDependencies":{"typescript":"5","vitest":"3"}}"#,
        ),
        (
            "src/components/Button/Button.tsx",
            "import styles from \"./Button.module.css\"\n\nexport const Button = () => <button className={styles.root} />\n",
        ),
        ("src/components/Button/Button.module.css", ".root{}"),
        (
            "src/components/Button/Button.test.tsx",
            "import { it } from \"vitest\"\n",
        ),
        (
            "src/components/Button/index.ts",
            "export * from \"./Button\"\n",
        ),
    ]);
    let files = create(&root, Kind::ReactComponent, "src/components", "user-menu");
    assert_eq!(
        files,
        [
            "src/components/UserMenu/UserMenu.tsx",
            "src/components/UserMenu/UserMenu.module.css",
            "src/components/UserMenu/UserMenu.test.tsx",
            "src/components/UserMenu/index.ts",
        ]
    );
    let source = read(&root, &files[0]);
    assert!(source.contains("export const UserMenu = ("), "{source}");
    assert!(
        source.contains("import styles from \"./UserMenu.module.css\"\n"),
        "{source}"
    );
    assert_eq!(read(&root, &files[3]), "export * from \"./UserMenu\"\n");
    let hook = create(&root, Kind::ReactHook, "src/components", "useAuth");
    assert_eq!(hook, ["src/components/useAuth.ts"]);
}

#[test]
fn a_vue_component_keeps_the_project_habits() {
    let (_dir, root) = project(&[
        ("package.json", r#"{"dependencies":{"vue":"3"}}"#),
        (
            "src/components/AppHeader.vue",
            "<template><div/></template>\n<script setup lang=\"ts\"></script>\n<style scoped lang=\"scss\"></style>\n",
        ),
    ]);
    let files = create(&root, Kind::VueComponent, "src/components", "user list");
    assert_eq!(files, ["src/components/UserList.vue"]);
    let source = read(&root, &files[0]);
    assert!(source.starts_with("<template>"), "{source}");
    assert!(source.contains("<script setup lang=\"ts\">"));
    assert!(source.contains("<style scoped lang=\"scss\">"));
}

#[test]
fn spring_classes_land_in_the_right_package_and_know_their_neighbours() {
    let (_dir, root) = project(&[
        (
            "api/pom.xml",
            "<project><artifactId>api</artifactId><dependency>spring-boot lombok</dependency></project>",
        ),
        (
            "api/src/main/java/com/acme/shop/ShopApplication.java",
            "package com.acme.shop;\npublic class ShopApplication {}\n",
        ),
        (
            "api/src/main/java/com/acme/shop/web/CartController.java",
            "package com.acme.shop.web;\n@RequestMapping(\"/api/carts\")\npublic class CartController {}\n",
        ),
    ]);
    // Depuis la racine du module : le paquet de l'application, puis le sous-paquet saisi.
    let entity = create(&root, Kind::SpringEntity, "api", "model.Category");
    assert_eq!(
        entity,
        ["api/src/main/java/com/acme/shop/model/Category.java"]
    );
    let source = read(&root, &entity[0]);
    assert!(source.starts_with("package com.acme.shop.model;\n"));
    assert!(source.contains("import jakarta.persistence.Entity;"));
    assert!(source.contains("@Getter"));

    let dir = "api/src/main/java/com/acme/shop";
    let repository = create(&root, Kind::SpringRepository, dir, "Category");
    assert!(read(&root, &repository[0]).contains("import com.acme.shop.model.Category;"));
    let service = create(&root, Kind::SpringService, dir, "CategoryService");
    assert!(
        read(&root, &service[0]).contains("private final CategoryRepository categoryRepository;")
    );
    let controller = create(&root, Kind::SpringController, dir, "category");
    let source = read(&root, &controller[0]);
    assert!(
        source.contains("@RequestMapping(\"/api/categories\")"),
        "{source}"
    );
    assert!(source.contains("@RequiredArgsConstructor"));

    let test = create(&root, Kind::JavaTest, dir, "Category");
    assert_eq!(test, ["api/src/test/java/com/acme/shop/CategoryTest.java"]);
}

#[test]
fn a_rust_module_is_declared_where_it_belongs() {
    let (_dir, root) = project(&[
        ("Cargo.toml", "[package]\nname = \"x\"\n"),
        (
            "src/lib.rs",
            "//! Doc.\n\npub mod alpha;\npub mod zeta;\n\nfn f() {}\n",
        ),
        ("src/alpha.rs", ""),
        ("src/zeta.rs", ""),
    ]);
    let files = create(&root, Kind::RustModule, "", "HttpClient");
    assert_eq!(files, ["src/http_client.rs"]);
    assert_eq!(
        read(&root, "src/lib.rs"),
        "//! Doc.\n\npub mod alpha;\npub mod http_client;\npub mod zeta;\n\nfn f() {}\n"
    );
}

#[test]
fn what_is_offered_depends_on_where_you_are() {
    let (_dir, root) = project(&[
        (
            "front/package.json",
            r#"{"dependencies":{"@angular/core":"19"}}"#,
        ),
        ("api/go.mod", "module example.com/api\n"),
        ("api/main.go", "package main\n"),
    ]);
    let stack = stack::detect(&root);
    let front = kinds(&stack, &root.join("front/src"));
    assert!(front.contains(&Kind::AngularComponent) && !front.contains(&Kind::GoFile));
    assert_eq!(kinds(&stack, &root.join("api")), [Kind::GoFile]);
    assert!(kinds(&stack, &root).is_empty());
    for kind in front {
        assert_eq!(Kind::from_id(&kind.id()), Some(kind));
    }
    // Un nom qui sort du dossier est refusé.
    for name in ["../x", "/etc/x", "a/../../b", "1abc", ""] {
        assert!(
            plan(&stack, Kind::GoFile, &root.join("api"), name).is_err(),
            "{name}"
        );
    }
    let go = create(&root, Kind::GoFile, "api", "user-store");
    assert!(read(&root, &go[0]).starts_with("package main\n"));
}

/// Le chemin et le texte du test créé avec `kind`, et le nom de l'outil.
fn spec(files: &[(&str, &str)], kind: Kind, dir: &str, name: &str) -> (String, String, String) {
    let (_dir, root) = project(files);
    let stack = stack::detect(&root);
    let plan = plan(&stack, kind, &root.join(dir), name).unwrap();
    let (path, content) = plan
        .create
        .iter()
        .find(|(p, _)| {
            let p = crate::platform::slashed(p);
            [
                ".spec.",
                ".test.",
                "Test.java",
                "Test.kt",
                "_test.",
                "/test_",
            ]
            .iter()
            .any(|s| p.contains(s))
        })
        .expect("un fichier de test")
        .clone();
    let path = crate::platform::slashed(path.strip_prefix(&root).unwrap());
    (path, content, plan.tested.unwrap())
}

#[test]
fn an_angular_spec_is_written_for_the_test_tool_of_the_project() {
    // Karma par la cible `test`, avec zone.js : des globales et `detectChanges`.
    let (path, content, tool) = spec(
        &[
            (
                "package.json",
                r#"{"dependencies":{"@angular/core":"18.0.0","zone.js":"0.14"},"devDependencies":{"karma":"6","jasmine-core":"5"}}"#,
            ),
            (
                "angular.json",
                r#"{"projects":{"a":{"root":"","architect":{"test":{"builder":"@angular-devkit/build-angular:karma"}}}}}"#,
            ),
        ],
        Kind::AngularComponent,
        "src",
        "card",
    );
    assert_eq!(path, "src/card/card.component.spec.ts");
    assert_eq!(tool, "Jasmine (Karma)");
    assert!(content.contains("fixture.detectChanges();"), "{content}");
    assert!(!content.contains("vitest"));

    // Angular 21 : Vitest avec des globales, sans zone.js.
    let (path, content, tool) = spec(
        &[
            (
                "package.json",
                r#"{"dependencies":{"@angular/core":"21.0.0"}}"#,
            ),
            (
                "angular.json",
                r#"{"projects":{"a":{"root":"","architect":{"test":{"builder":"@angular/build:unit-test"}}}}}"#,
            ),
        ],
        Kind::AngularComponent,
        "src",
        "card",
    );
    assert_eq!(path, "src/card/card.spec.ts");
    assert_eq!(tool, "Vitest");
    assert!(content.contains("await fixture.whenStable();"), "{content}");
    assert!(!content.contains("from 'vitest'"));

    // Vitest sans globales (configuration à part) : les imports sont écrits.
    let (_, content, tool) = spec(
        &[
            (
                "package.json",
                r#"{"dependencies":{"@angular/core":"19.0.0"},"devDependencies":{"vitest":"3"}}"#,
            ),
            ("vite.config.ts", "export default {}"),
        ],
        Kind::AngularService,
        "src",
        "cart",
    );
    assert_eq!(tool, "Vitest");
    assert!(
        content.starts_with("import { beforeEach, describe, expect, it } from 'vitest';\n"),
        "{content}"
    );

    // Jest et Spectator, comme les tests voisins.
    let (_, content, tool) = spec(
        &[
            (
                "package.json",
                r#"{"dependencies":{"@angular/core":"18.0.0"},"devDependencies":{"jest":"29","jest-preset-angular":"14","@ngneat/spectator":"19"}}"#,
            ),
            (
                "src/a.component.spec.ts",
                "import { createComponentFactory } from '@ngneat/spectator/jest';\ndescribe('a', () => {});",
            ),
        ],
        Kind::AngularComponent,
        "src",
        "card",
    );
    assert_eq!(tool, "Jest");
    assert!(
        content.contains("from '@ngneat/spectator/jest';"),
        "{content}"
    );
    assert!(content.contains("createComponentFactory(CardComponent)"));

    // Gardes et intercepteurs ont aussi leur test ; `skipTests` les retire.
    let (_, content, _) = spec(
        &[(
            "package.json",
            r#"{"dependencies":{"@angular/core":"19.0.0"}}"#,
        )],
        Kind::AngularGuard,
        "src",
        "auth",
    );
    assert!(content.contains("TestBed.runInInjectionContext(() => authGuard(...guardParameters))"));
    let (_dir, root) = project(&[
        (
            "package.json",
            r#"{"dependencies":{"@angular/core":"19.0.0"}}"#,
        ),
        (
            "angular.json",
            r#"{"schematics":{"@schematics/angular:component":{"skipTests":true}}}"#,
        ),
    ]);
    let files = create(&root, Kind::AngularComponent, "src", "card");
    assert!(files.iter().all(|f| !f.contains("spec")), "{files:?}");
}

#[test]
fn the_other_ecosystems_test_with_their_own_tools() {
    let (path, content, tool) = spec(
        &[
            (
                "package.json",
                r#"{"dependencies":{"react":"19"},"devDependencies":{"jest":"29"}}"#,
            ),
            ("src/A.tsx", "export default function A() {}"),
        ],
        Kind::ReactComponent,
        "src",
        "card",
    );
    assert_eq!(
        (path.as_str(), tool.as_str()),
        ("src/Card.test.tsx", "Jest")
    );
    assert!(
        content.contains("renderToStaticMarkup(<Card />)"),
        "{content}"
    );

    let (path, content, _) = spec(
        &[(
            "package.json",
            r#"{"dependencies":{"vue":"3"},"devDependencies":{"vitest":"3","typescript":"5","@vue/test-utils":"2"}}"#,
        )],
        Kind::VueComponent,
        "src",
        "card",
    );
    assert_eq!(path, "src/Card.spec.ts");
    assert!(
        content.contains("const wrapper = mount(Card);"),
        "{content}"
    );

    let (path, content, tool) = spec(
        &[("package.json", r#"{"dependencies":{"@nestjs/core":"11"}}"#)],
        Kind::NestService,
        "src",
        "user",
    );
    assert_eq!(
        (path.as_str(), tool.as_str()),
        ("src/user/user.service.spec.ts", "Jest")
    );
    assert!(content.contains("providers: [UserService],"));

    let java = [
        (
            "pom.xml",
            "<project><artifactId>spring-boot-starter-test</artifactId></project>",
        ),
        (
            "src/main/java/com/a/FooRepository.java",
            "package com.a;\npublic interface FooRepository {}\n",
        ),
    ];
    let (path, content, tool) = spec(&java, Kind::SpringService, "src/main/java/com/a", "foo");
    assert_eq!(path, "src/test/java/com/a/FooServiceTest.java");
    assert_eq!(tool, "JUnit 5 + Mockito");
    assert!(
        content.contains("@Mock\n    private FooRepository fooRepository;"),
        "{content}"
    );
    assert!(content.contains("@InjectMocks\n    private FooService fooService;"));

    let (_, content, tool) = spec(
        &[
            ("pom.xml", "<project/>"),
            (
                "src/test/java/com/a/OldTest.java",
                "import org.junit.Test;\npublic class OldTest {}",
            ),
        ],
        Kind::JavaClass,
        "src/main/java/com/a",
        "Bar",
    );
    assert_eq!(tool, "JUnit 4");
    assert!(content.contains("public class BarTest {"), "{content}");

    let (path, content, _) = spec(
        &[("requirements.txt", "pytest\n")],
        Kind::PythonClass,
        "app",
        "user store",
    );
    assert_eq!(path, "app/test_user_store.py");
    assert!(
        content.starts_with("from app.user_store import UserStore"),
        "{content}"
    );
}

#[test]
fn without_a_test_tool_no_test_is_invented() {
    let (_dir, root) = project(&[("package.json", r#"{"dependencies":{"react":"19"}}"#)]);
    assert_eq!(
        create(&root, Kind::ReactComponent, "src", "card"),
        ["src/Card.jsx"]
    );
    let (_dir, root) = project(&[("pom.xml", "<project/>")]);
    assert_eq!(
        create(&root, Kind::JavaClass, "", "Foo"),
        ["src/main/java/Foo.java"]
    );
}

/// Le test proposé pour `file` : son chemin, son texte et l'outil.
fn generated(files: &[(&str, &str)], file: &str) -> (String, String, String) {
    let (_dir, root) = project(files);
    let stack = stack::detect(&root);
    let plan = test_for(&stack, &root.join(file)).unwrap();
    let (path, content) = plan.create.iter().chain(&plan.edit).next().unwrap().clone();
    let path = crate::platform::slashed(path.strip_prefix(&root).unwrap());
    (path, content, plan.tested.unwrap())
}

#[test]
fn the_test_of_an_existing_angular_class_provides_what_it_asks_for() {
    let package = r#"{"dependencies":{"@angular/core":"19.0.0"},"devDependencies":{"karma":"6"}}"#;
    let service = "import { HttpClient } from '@angular/common/http';\nimport { Injectable, inject } from '@angular/core';\nimport { Router } from '@angular/router';\nimport { Log } from './log';\n\n@Injectable({ providedIn: 'root' })\nexport class CartService {\n  private http = inject(HttpClient);\n\n  constructor(private router: Router, private log: Log) {}\n\n  total(items: number[]): number {\n    return 0;\n  }\n\n  private reset() {\n  }\n\n  async checkout() {\n  }\n}\n";
    let (path, content, tool) = generated(
        &[("package.json", package), ("src/cart.service.ts", service)],
        "src/cart.service.ts",
    );
    assert_eq!(
        (path.as_str(), tool.as_str()),
        ("src/cart.service.spec.ts", "Jasmine (Karma)")
    );
    for expected in [
        "import { provideHttpClientTesting } from '@angular/common/http/testing';",
        "providers: [provideHttpClient(), provideHttpClientTesting(), provideRouter([]), { provide: Log, useValue: {} }],",
        "import { Log } from './log';",
        "import { CartService } from './cart.service';",
        "xit('total', () => {});",
        "xit('checkout', () => {});",
    ] {
        assert!(content.contains(expected), "{expected}\n{content}");
    }
    assert!(!content.contains("reset"), "{content}");

    let component = "import { Component, input } from '@angular/core';\n\n@Component({ selector: 'a-card', template: '' })\nexport class Card {\n  readonly title = input.required<string>();\n  ngOnInit() {\n  }\n}\n";
    let (_, content, _) = generated(
        &[("package.json", package), ("src/card.ts", component)],
        "src/card.ts",
    );
    assert!(
        content.contains("fixture.componentRef.setInput('title', '');"),
        "{content}"
    );
    assert!(!content.contains("ngOnInit"));
}

#[test]
fn other_existing_files_get_a_test_that_matches_them() {
    let jest = r#"{"devDependencies":{"jest":"29"}}"#;
    let (path, content, _) = generated(
        &[
            ("package.json", jest),
            (
                "src/money.ts",
                "export function format(n: number) { return n; }\nexport default class Money {}\n",
            ),
        ],
        "src/money.ts",
    );
    assert_eq!(path, "src/money.test.ts");
    assert!(
        content.contains("import Money, { format } from './money';"),
        "{content}"
    );
    assert!(content.contains("it('exports format', () => {"));

    let java = "package com.a;\n\nimport com.a.db.OrderRepository;\nimport org.springframework.stereotype.Service;\n\n@Service\n@RequiredArgsConstructor\npublic class OrderService {\n\n    private final OrderRepository orders;\n\n    public List<Order> findAll() {\n        return orders.findAll();\n    }\n}\n";
    let (path, content, tool) = generated(
        &[
            ("pom.xml", "<a>spring-boot-starter-test</a>"),
            ("src/main/java/com/a/OrderService.java", java),
        ],
        "src/main/java/com/a/OrderService.java",
    );
    assert_eq!(path, "src/test/java/com/a/OrderServiceTest.java");
    assert_eq!(tool, "JUnit 5 + Mockito");
    for expected in [
        "import com.a.db.OrderRepository;",
        "@Mock\n    private OrderRepository orders;",
        "@Disabled(\"À écrire\")\n    void findAll() {",
    ] {
        assert!(content.contains(expected), "{expected}\n{content}");
    }

    let (path, content, _) = generated(
        &[
            ("Cargo.toml", "[package]\nname = \"a\"\n"),
            ("src/lib.rs", "pub fn parse() {}\nfn hidden() {}\n"),
        ],
        "src/lib.rs",
    );
    assert_eq!(path, "src/lib.rs");
    assert!(content.contains("fn parse() {}\n}\n"), "{content}");
    assert!(!content.contains("fn hidden() {}\n    #"));

    let (path, content, _) = generated(
        &[
            ("requirements.txt", "pytest\n"),
            (
                "app/store.py",
                "class Store:\n    pass\n\ndef load():\n    pass\n",
            ),
        ],
        "app/store.py",
    );
    assert_eq!(path, "app/test_store.py");
    assert!(
        content.contains("def test_load():\n    assert store.load is not None"),
        "{content}"
    );
}

#[test]
fn a_test_already_written_is_opened_instead() {
    let (_dir, root) = project(&[
        ("package.json", r#"{"devDependencies":{"vitest":"3"}}"#),
        ("src/a.ts", "export const a = 1;\n"),
        ("src/__tests__/a.test.ts", ""),
    ]);
    let stack = stack::detect(&root);
    let plan = test_for(&stack, &root.join("src/a.ts")).unwrap();
    assert!(plan.create.is_empty());
    assert_eq!(plan.open, root.join("src/__tests__/a.test.ts"));
    assert!(test_for(&stack, &plan.open).is_err());
}

#[test]
fn an_angular_page_gets_its_route_and_nest_classes_their_module() {
    let (_dir, root) = project(&[
        (
            "package.json",
            r#"{"dependencies":{"@angular/core":"19.0.0"}}"#,
        ),
        (
            "src/app/app.routes.ts",
            "import { Routes } from '@angular/router';\n\nexport const routes: Routes = [\n  { path: '**', redirectTo: '' },\n];\n",
        ),
    ]);
    let stack = stack::detect(&root);
    let made = plan(
        &stack,
        Kind::AngularPage,
        &root.join("src/app"),
        "order list",
    )
    .unwrap();
    let (file, routes) = &made.edit[0];
    assert!(file.ends_with("app.routes.ts"));
    assert!(
        routes.contains("{ path: 'order-list', loadComponent: () => import('./order-list/order-list.component').then((m) => m.OrderListComponent) },\n  { path: '**'"),
        "{routes}"
    );

    let (_dir, root) = project(&[
        ("package.json", r#"{"dependencies":{"@nestjs/core":"11"}}"#),
        (
            "src/app.module.ts",
            "import { Module } from '@nestjs/common';\n\n@Module({\n  imports: [],\n})\nexport class AppModule {}\n",
        ),
    ]);
    let stack = stack::detect(&root);
    let made = plan(&stack, Kind::NestService, &root.join("src"), "user").unwrap();
    let module = &made.edit[0].1;
    assert!(
        module.contains("\n  providers: [UserService],\n  imports: [],"),
        "{module}"
    );
    assert!(
        module.contains("import { UserService } from './user/user.service';"),
        "{module}"
    );
    let made = plan(&stack, Kind::NestModule, &root.join("src"), "order").unwrap();
    assert!(made.edit[0].1.contains("imports: [OrderModule]"));
}

#[test]
fn templates_of_the_project_are_copied_under_the_new_name() {
    let (_dir, root) = project(&[(
        ".kiln/templates/store/{{kebab}}.store.ts",
        "export class {{pascal}}Store { readonly key = '{{snake}}'; }\n",
    )]);
    assert_eq!(custom_templates(&root), ["store"]);
    let made = custom_plan(&root, "store", &root.join("src"), "shared/user cart").unwrap();
    apply(&made).unwrap();
    assert_eq!(made.open, root.join("src/shared/user-cart.store.ts"));
    assert_eq!(
        std::fs::read_to_string(&made.open).unwrap(),
        "export class UserCartStore { readonly key = 'user_cart'; }\n"
    );
    assert!(custom_plan(&root, "store", &root.join("src"), "shared/user cart").is_err());
    assert!(custom_plan(&root, "store", &root, "../dehors").is_err());
}
