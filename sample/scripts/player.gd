class_name Player
extends CharacterBody2D

signal health_changed(value: int)

const SPEED := 220.0

@export var max_health: int = 100
@onready var sprite := $Sprite
var health := 100


func _physics_process(_delta: float) -> void:
	velocity.x = Input.get_axis("move_left", "move_right") * SPEED
	move_and_slide()


func take_damage(amount: int) -> void:
	health = maxi(health - amount, 0)
	sprite.modulate = Color.RED
	health_changed.emit(health)
